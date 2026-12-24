using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's preference reads (session_native/ui_preferences)
// fall back exactly when managed does. Each row is one preferences.json read
// through the real UiPreferenceStore.LoadAsync, which the Tray and the THX
// controller use, and the real SpecialKeyBindingSource, which feeds the
// function row, the special keys and the THX coordinator. The per-member rows
// come from the recorded binding contract (ui-preference-schema.json): every
// member path of UiPreferences receives each JSON kind and the values its type
// treats specially, inside an otherwise valid file. The structural rows cover
// the grammar, depth, byte order marks, names, surrogates, invalid UTF-8,
// LoadAsync's future-dashboard path and the size limit. Regenerate with
// OPENBLADE_REGENERATE_UI_PREFERENCE_VECTORS set to the output directory.
public sealed class UiPreferenceNativeVectorTests
{
    private const string VectorsFile = "ui-preference-vectors.json";
    private const string SchemaFile = "ui-preference-schema.json";
    private const string RegenerateVariable = "OPENBLADE_REGENERATE_UI_PREFERENCE_VECTORS";

    private const string Comment =
        "Recorded by UiPreferenceNativeVectorTests; regenerate with OPENBLADE_REGENERATE_UI_PREFERENCE_VECTORS "
        + "set to this directory. content is preferences.json (null for no file; base64 holds the bytes "
        + "instead where they are not UTF-8; bom prefixes a UTF-8 byte order mark; with size, PAD is "
        + "replaced by x so the file is exactly size bytes). load is UiPreferenceStore.LoadAsync: read, "
        + "default (it returned UiPreferences.Default) or throws; thx is its ThxAudioIntegrationEnabled "
        + "(false when it throws), which the THX controller reads. source is "
        + "SpecialKeyBindingSource.ReloadIfChangedAsync on a fresh source: read or failed; when read, "
        + "observedThx is the THX integration PreferencesObserved reports (false when it fails), "
        + "functionRowBackend the normalized backend, snapTapEnabled and snapTapBackend (normalized) the SnapTap "
        + "selection, and bindings the five normalized actions by slot.";

    private const string Base = "\"thxAudioIntegrationEnabled\":true,\"functionRowBackend\":\"RazerDriver\"";

    [Fact]
    public async Task NativeUiPreferenceVectors_MatchTheManagedReads()
    {
        JsonObject schema = JsonNode.Parse(
            File.ReadAllText(Path.Combine(AppContext.BaseDirectory, SchemaFile)))!.AsObject();
        List<Row> rows = [.. StructuralRows(), .. MemberRows(schema)];
        Assert.Equal(rows.Count, rows.Select(row => row.Name).Distinct().Count());
        var recorded = new JsonArray();
        string directory = Path.Combine(Path.GetTempPath(), $"openblade-native-preferences-{Guid.NewGuid():N}");
        Directory.CreateDirectory(directory);
        try
        {
            foreach (Row row in rows)
            {
                recorded.Add(await RecordAsync(directory, row));
            }
        }
        finally
        {
            Directory.Delete(directory, recursive: true);
        }

        var observed = new JsonObject { ["comment"] = Comment, ["rows"] = recorded };
        string text = observed.ToJsonString(new JsonSerializerOptions
        {
            WriteIndented = true,
            Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
        }) + "\n";
        string? output = Environment.GetEnvironmentVariable(RegenerateVariable);
        if (!string.IsNullOrEmpty(output))
        {
            File.WriteAllText(Path.Combine(output, VectorsFile), text.ReplaceLineEndings("\n"),
                new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }
        JsonNode committed = JsonNode.Parse(File.ReadAllText(Path.Combine(AppContext.BaseDirectory, VectorsFile)))!;
        Assert.True(JsonNode.DeepEquals(committed, observed),
            "The committed ui-preference-vectors.json differs from the managed reads.");
    }

    private sealed record Row(string Name, string? Content, byte[]? Bytes = null, bool Bom = false, int? Size = null);

    private static Row Text(string name, string content, bool bom = false, int? size = null) =>
        new(name, content.Replace('\'', '"'), Bom: bom, Size: size);

    private static Row Raw(string name, string prefix, byte[] middle, string suffix) =>
        new(name, null, [.. Encoding.UTF8.GetBytes(prefix.Replace('\'', '"')), .. middle,
            .. Encoding.UTF8.GetBytes(suffix.Replace('\'', '"'))]);

    private static IEnumerable<Row> StructuralRows()
    {
        string nested(int depth) => new string('[', depth) + new string(']', depth);
        string objects(int depth) =>
            string.Concat(Enumerable.Repeat("{'a':", depth)) + "1" + new string('}', depth);
        byte[] invalid = [0xFF];
        byte[] encodedSurrogate = [0xED, 0xA0, 0x80];
        byte[] overlong = [0xC0, 0xAF];
        const int Mebibyte = 1024 * 1024;
        return
        [
            new("no file", null),
            Text("valid", "{" + Base + "}"),
            Text("empty object", "{}"),
            Text("empty", ""),
            Text("white space only", " \r\n\t"),
            Text("a null root", "null"),
            Text("an array root", "[]"),
            Text("a number root", "1"),
            Text("a string root", "'x'"),
            Text("a true root", "true"),
            Text("two roots", "{} {}"),
            Text("trailing text", "{" + Base + "}x"),
            Text("surrounding white space", " \n{" + Base + "}\r\n "),
            Text("a form feed between tokens", "{\f" + Base + "}"),
            Text("a vertical tab between tokens", "{" + Base + "\v}"),
            Text("unterminated", "{" + Base),
            Text("a trailing comma", "{" + Base + ",}"),
            Text("a trailing comma in an unknown array", "{" + Base + ",'x':[1,]}"),
            Text("a block comment", "{/*c*/" + Base + "}"),
            Text("a line comment", "{" + Base + "}//c"),
            new("single quotes", "{" + Base + ",'x':1}"),
            Text("a leading zero", "{" + Base + ",'x':01}"),
            Text("a plus sign", "{" + Base + ",'x':+1}"),
            Text("a bare fraction", "{" + Base + ",'x':.5}"),
            Text("a bare point", "{" + Base + ",'x':1.}"),
            Text("a bare minus", "{" + Base + ",'x':-}"),
            Text("an exponent sign", "{" + Base + ",'x':1E+2}"),
            Text("an exponent without digits", "{" + Base + ",'x':1e}"),
            Text("an exponent sign without digits", "{" + Base + ",'x':1e+}"),
            Text("a negative zero fraction", "{" + Base + ",'x':-0.0e-0}"),
            Text("NaN", "{" + Base + ",'x':NaN}"),
            Text("Infinity", "{" + Base + ",'x':Infinity}"),
            Text("a capitalized literal", "{" + Base + ",'x':True}"),
            Text("a number out of range in an unknown member", "{" + Base + ",'x':1e999}"),
            Text("an invalid escape", "{" + Base + ",'x':'\\x'}"),
            Text("a short unicode escape", "{" + Base + ",'x':'\\u12'}"),
            Text("a unicode escape with a non-hex digit", "{" + Base + ",'x':'\\u12G4'}"),
            Text("an upper-case unicode escape", "{" + Base + ",'x':'\\u00E9'}"),
            Text("a raw tab in a string", "{" + Base + ",'x':'a\tb'}"),
            Text("a raw delete in a string", "{" + Base + ",'x':'a\u007Fb'}"),
            Text("a raw non-ASCII string", "{" + Base + ",'x':'\u00E9\u4E2D\U0001F600'}"),
            Text("an escaped solidus", "{" + Base + ",'customAccentColor':'\\/'}"),
            Text("63 nested arrays", "{" + Base + ",'x':" + nested(63) + "}"),
            Text("64 nested arrays", "{" + Base + ",'x':" + nested(64) + "}"),
            Text("63 nested objects", "{" + Base + ",'x':" + objects(63) + "}"),
            Text("64 nested objects", "{" + Base + ",'x':" + objects(64) + "}"),
            Text("64 nested arrays in a known list", "{" + Base + ",'cardOrders':" + nested(64) + "}"),
            Text("brackets in a string", "{" + Base + ",'x':'\\\"" + new string('[', 70) + "'}"),
            Text("a byte order mark", "{" + Base + "}", bom: true),
            Text("two byte order marks", "\uFEFF{" + Base + "}", bom: true),
            Text("a byte order mark only", "", bom: true),
            Text("an upper-case name", "{'THXAUDIOINTEGRATIONENABLED':true,'FUNCTIONROWBACKEND':'RazerDriver'}"),
            Text("an escaped name", "{'thx\\u0041udioIntegrationEnabled':true,'functionRow\\u0042ackend':'RazerDriver'}"),
            Text("a dotless i in a name", "{'thxAud\u0131oIntegrationEnabled':true,'functionRowBackend':'RazerDriver'}"),
            Text("a long s in a name", "{'thxAudioIntegrationEnabled':true,'\u017FnapTapEnabled':'yes'}"),
            Text("a Kelvin sign in a name", "{" + Base + ",'\u212Aey':1}"),
            Text("a case-variant repeat of the backend", "{'thxAudioIntegrationEnabled':true,'functionRowBackend':'WindowsHook','functionrowbackend':2}"),
            Text("a wrong backend, then a valid one", "{'thxAudioIntegrationEnabled':true,'functionRowBackend':true,'functionRowBackend':2}"),
            Text("a getter-only member of the wrong kind", "{" + Base + ",'effectiveLanguage':{'a':[1]},'effectiveDashboardCards':5}"),
            Text("metadata names", "{" + Base + ",'$id':'1','$ref':'2','$type':'x','$values':[]}"),
            Text("a lone surrogate in an unknown member", "{" + Base + ",'x':'\\ud800'}"),
            Text("a lone low surrogate in an unknown member", "{" + Base + ",'x':'\\udc00'}"),
            Text("a surrogate pair in a known string", "{" + Base + ",'customAccentColor':'\\ud83d\\ude00'}"),
            Text("reversed surrogates in a known string", "{" + Base + ",'customAccentColor':'\\ude00\\ud83d'}"),
            Text("a lone surrogate in a known string", "{" + Base + ",'customAccentColor':'\\ud800'}"),
            Text("a lone surrogate in an input string", "{" + Base + ",'specialKeyBindings':[{'slot':'M1','action':{'kind':'TypeText','value':'\\ud800'}}]}"),
            Text("a lone surrogate in a root name", "{" + Base + ",'\\ud800':1}"),
            Text("a lone surrogate in a known nested name", "{" + Base + ",'notifications':{'\\ud800':1}}"),
            Text("a lone surrogate in an unknown nested name", "{" + Base + ",'x':{'\\ud800':1}}"),
            Text("a lone surrogate in an input nested name", "{" + Base + ",'specialKeyBindings':[{'\\ud800':1}]}"),
            Raw("invalid UTF-8 in an unknown member", "{" + Base + ",'x':'a", invalid, "'}"),
            Raw("invalid UTF-8 in a known string", "{" + Base + ",'customAccentColor':'a", invalid, "'}"),
            Raw("invalid UTF-8 in an input string", "{" + Base + ",'specialKeyBindings':[{'action':{'kind':'TypeText','value':'a", invalid, "'}}]}"),
            Raw("an encoded surrogate in an unknown member", "{" + Base + ",'x':'", encodedSurrogate, "'}"),
            Raw("an encoded surrogate in a known string", "{" + Base + ",'customAccentColor':'", encodedSurrogate, "'}"),
            Raw("an overlong encoding in a known string", "{" + Base + ",'customAccentColor':'", overlong, "'}"),
            Raw("invalid UTF-8 in a root name", "{" + Base + ",'x", invalid, "':1}"),
            Raw("invalid UTF-8 in a known nested name", "{" + Base + ",'notifications':{'x", invalid, "':1}}"),
            Raw("invalid UTF-8 in an unknown nested name", "{" + Base + ",'x':{'x", invalid, "':1}}"),
            Raw("invalid UTF-8 in an input nested name", "{" + Base + ",'specialKeyBindings':[{'x", invalid, "':1}]}"),
            Raw("invalid UTF-8 outside a string", "{" + Base + ",'x':", invalid, "}"),
            Text("a null binding", "{" + Base + ",'specialKeyBindings':[null]}"),
            Text("a null binding after a valid one", "{" + Base + ",'specialKeyBindings':[{'slot':'M2','action':{'kind':'Disabled'}},null]}"),
            Text("a null binding in an earlier repeat", "{" + Base + ",'specialKeyBindings':[null],'specialKeyBindings':[{'slot':'M2','action':{'kind':'Disabled'}}]}"),
            // Names combine by OR: M2 and M3 are M4, Disabled and KeyboardShortcut the next kind.
            Text("combined slot names", "{" + Base + ",'specialKeyBindings':[{'slot':'M2, M3','action':{'kind':'Disabled'}}]}"),
            Text("combined kind names", "{" + Base + ",'specialKeyBindings':[{'slot':'M1','action':{'kind':'Disabled, KeyboardShortcut','value':'x'}}]}"),
            Text("a binding without an action", "{" + Base + ",'specialKeyBindings':[{'slot':'M2'}]}"),
            Text("a future dashboard", "{" + Base + ",'trayDashboard':{'schemaVersion':3}}"),
            Text("a future dashboard with malformed members", "{" + Base + ",'trayDashboard':{'schemaVersion':3,'controls':5,'sliders':[{'kind':'Purple'}]}}"),
            Text("a current dashboard with malformed members", "{" + Base + ",'trayDashboard':{'schemaVersion':2,'controls':5}}"),
            Text("a future dashboard after a malformed one", "{" + Base + ",'trayDashboard':5,'TrayDashboard':{'schemaVersion':3}}"),
            Text("a malformed dashboard after a future one", "{" + Base + ",'trayDashboard':{'schemaVersion':3},'TRAYDASHBOARD':{'controls':5}}"),
            Text("a dashboard schema version in text", "{" + Base + ",'trayDashboard':{'schemaVersion':'3'}}"),
            Text("a current dashboard schema version in text", "{" + Base + ",'trayDashboard':{'schemaVersion':'2'}}"),
            Text("a null dashboard schema version", "{" + Base + ",'trayDashboard':{'schemaVersion':null}}"),
            Text("a fractional dashboard schema version", "{" + Base + ",'trayDashboard':{'schemaVersion':3.5}}"),
            Text("a dashboard schema version out of range", "{" + Base + ",'trayDashboard':{'schemaVersion':2147483648}}"),
            Text("a future dashboard, then a text version", "{" + Base + ",'trayDashboard':{'schemaVersion':3,'schemaVersion':'x'}}"),
            Text("a text version, then a future dashboard", "{" + Base + ",'trayDashboard':{'schemaVersion':'x','schemaVersion':3}}"),
            Text("a future dashboard by an upper-case name", "{" + Base + ",'TRAYDASHBOARD':{'SCHEMAVERSION':3,'controls':5}}"),
            Text("a future dashboard and a malformed member", "{" + Base + ",'trayDashboard':{'schemaVersion':3},'theme':'Purple'}"),
            Text("a future dashboard and a lone surrogate in an unknown member", "{" + Base + ",'trayDashboard':{'schemaVersion':3},'x':'\\ud800'}"),
            Text("a future dashboard and a lone surrogate in an unknown array", "{" + Base + ",'trayDashboard':{'schemaVersion':3},'x':['\\ud800']}"),
            Text("a future dashboard and a lone surrogate in an unknown nested name", "{" + Base + ",'trayDashboard':{'schemaVersion':3},'x':{'\\ud800':1}}"),
            Text("a future dashboard holding a lone surrogate", "{" + Base + ",'trayDashboard':{'schemaVersion':3,'x':'\\ud800'}}"),
            Text("a lone surrogate name before a future version", "{" + Base + ",'trayDashboard':{'\\ud800':1,'schemaVersion':3}}"),
            Text("a lone surrogate name after a future version", "{" + Base + ",'trayDashboard':{'schemaVersion':3,'\\ud800':1}}"),
            Text("a lone surrogate root name after a future dashboard", "{" + Base + ",'trayDashboard':{'schemaVersion':3},'\\ud800':1}"),
            Raw("a future dashboard and invalid UTF-8 in an unknown member", "{" + Base + ",'trayDashboard':{'schemaVersion':3},'x':'", invalid, "'}"),
            Raw("a future dashboard and invalid UTF-8 in an unknown nested name", "{" + Base + ",'trayDashboard':{'schemaVersion':3},'x':{'x", invalid, "':1}}"),
            Raw("a future dashboard and invalid UTF-8 in a known string", "{" + Base + ",'trayDashboard':{'schemaVersion':3},'customAccentColor':'a", invalid, "'}"),
            Raw("a future dashboard and an encoded surrogate in a known string", "{" + Base + ",'trayDashboard':{'schemaVersion':3},'customAccentColor':'", encodedSurrogate, "'}"),
            Raw("a future dashboard and an escape beside invalid UTF-8", "{" + Base + ",'trayDashboard':{'schemaVersion':3},'customAccentColor':'\\u0041", invalid, "'}"),
            Raw("a future dashboard and invalid UTF-8 in an input string", "{" + Base + ",'trayDashboard':{'schemaVersion':3},'specialKeyBindings':[{'action':{'kind':'TypeText','value':'a", invalid, "'}}]}"),
            Raw("a future dashboard and invalid UTF-8 in a later root name", "{" + Base + ",'trayDashboard':{'schemaVersion':3},'x", invalid, "':1}"),
            Raw("a future dashboard and an escaped name beside invalid UTF-8", "{" + Base + ",'trayDashboard':{'schemaVersion':3},'notifications':{'\\u0078", invalid, "':1}}"),
            Text("a future dashboard and a lone surrogate in a known string", "{" + Base + ",'trayDashboard':{'schemaVersion':3},'customAccentColor':'\\ud800'}"),
            Text("a future dashboard and an escaped surrogate pair", "{" + Base + ",'trayDashboard':{'schemaVersion':3},'customAccentColor':'\\ud83d\\ude00','x':{'\\ud83d\\ude00':1}}"),
            Raw("a future dashboard holding invalid UTF-8","{" + Base + ",'trayDashboard':{'schemaVersion':3,'x':'", invalid, "'}}"),
            Raw("invalid UTF-8 in a dashboard name", "{" + Base + ",'trayDashboard':{'x", invalid, "':1}}"),
            Text("exactly a mebibyte", "{" + Base + ",'x':'PAD'}", size: Mebibyte),
            Text("exactly a mebibyte with a byte order mark", "{" + Base + ",'x':'PAD'}", bom: true, size: Mebibyte),
            Text("a byte over a mebibyte", "{" + Base + ",'x':'PAD'}", size: Mebibyte + 1),
        ];
    }

    // Each member path of UiPreferences with each JSON kind and its type's special values.
    private static IEnumerable<Row> MemberRows(JsonObject schema)
    {
        JsonObject objects = schema["objects"]!.AsObject();
        JsonObject enums = schema["enums"]!.AsObject();
        var rows = new List<Row>();

        void Member(string path, Func<string, string> wrap, JsonObject type)
        {
            foreach ((string label, string value) in Values(type, enums))
            {
                rows.Add(Text($"{path} = {label}", "{" + wrap(value) + "}"));
            }
            string kind = (string)type["kind"]!;
            if (kind == "object")
            {
                Object(path, wrap, (string)type["object"]!);
            }
            else if (kind == "list")
            {
                JsonObject element = type["element"]!.AsObject();
                Member(path + "[0]", value => wrap("[" + value + "]"), element);
            }
        }

        void Object(string path, Func<string, string> wrap, string name)
        {
            foreach (JsonNode? member in objects[name]!.AsArray())
            {
                string memberName = (string)member!["name"]!;
                Member(path.Length == 0 ? memberName : path + "." + memberName,
                    value => wrap(Inner(path.Length == 0, memberName, value)),
                    member["type"]!.AsObject());
            }
        }

        Object("", value => value, (string)schema["roots"]!["preferences"]!);
        return rows;

        // The root keeps the base members; a member path the base names replaces them.
        static string Inner(bool root, string name, string value)
        {
            string member = "'" + name + "':" + value;
            if (!root)
            {
                return "{" + member + "}";
            }
            return name is "thxAudioIntegrationEnabled" ? member + ",'functionRowBackend':'RazerDriver'"
                : name is "functionRowBackend" ? "'thxAudioIntegrationEnabled':true," + member
                : Base.Replace('"', '\'') + "," + member;
        }
    }

    private static IEnumerable<(string Label, string Value)> Values(JsonObject type, JsonObject enums)
    {
        string kind = (string)type["kind"]!;
        var values = new List<(string, string)>
        {
            ("null", "null"), ("true", "true"), ("1", "1"), ("text", "'x'"), ("an array", "[]"), ("an object", "{}"),
        };
        switch (kind)
        {
            case "boolean":
                values.AddRange([("false", "false"), ("text true", "'true'"), ("0", "0")]);
                break;
            case "int32":
                values.AddRange([
                    ("-0", "-0"), ("1.5", "1.5"), ("1e1", "1e1"), ("2147483647", "2147483647"),
                    ("2147483648", "2147483648"), ("-2147483649", "-2147483649"), ("text 7", "'7'"),
                    ("text +7", "'+7'"), ("text 007", "'007'"), ("text -0", "'-0'"), ("text padded", "' 7'"),
                    ("text 1e1", "'1e1'"), ("escaped text 7", "'\\u0037'"), ("empty text", "''"),
                    ("text out of range", "'2147483648'")]);
                break;
            case "string":
                values.AddRange([
                    ("empty text", "''"), ("a surrogate pair", "'\\ud83d\\ude00'"), ("a lone surrogate", "'\\ud800'"),
                    ("a lone low surrogate", "'\\udc00x'"), ("an escaped null", "'\\u0000'")]);
                break;
            case "dateTimeOffset":
                foreach (string date in Dates)
                {
                    values.Add(("date " + date, "'" + date + "'"));
                }
                break;
            case "enum":
                values.AddRange(EnumValues(enums[(string)type["enum"]!]!.AsArray()));
                break;
            case "converter":
                values.AddRange(ConverterValues((string)type["converter"]!, enums[(string)type["enum"]!]!.AsArray()));
                break;
            case "list":
                values.Add(("an empty list", "[]"));
                values.Add(("a null element", "[null]"));
                break;
            case "object":
                values.AddRange([
                    ("an unknown member", "{'x':1}"), ("a lone surrogate in an unknown member", "{'x':'\\ud800'}"),
                    ("a lone surrogate name", "{'\\ud800':1}")]);
                break;
            default:
                throw new InvalidOperationException(kind);
        }
        return values.DistinctBy(value => value.Item1);
    }

    private static readonly string[] Dates =
    [
        "2026-01-02", "2026-01-02T03:04", "2026-01-02T03:04:05", "2026-01-02T03:04:05Z",
        "2026-01-02T03:04:05.1234567+01:00", "2026-01-02T03:04:05.1234567890123456Z",
        "2026-01-02T03:04:05.12345678901234567Z", "2026-01-02T03:04:05.Z", "2026-01-02T03:04:05.",
        "2026-01-02T03:04:05.5", "2026-01-02T03:04Z", "2026-01-02T03:04+01", "2026-01-02T03:04:05-00:00",
        "2026-01-02T03:04:05+14:00", "2026-01-02T03:04:05-14:00", "2026-01-02T03:04:05+14:01",
        "2026-01-02T03:04:05+15", "2026-01-02T03:04:05+0100", "2026-01-02T03:04:05+01:5",
        "2026-01-02T03:04:05+01:60", "2026-02-29", "2024-02-29", "2100-02-29", "2000-02-29",
        "2026-02-30", "2026-04-31", "2026-13-01", "2026-00-01", "2026-01-00", "0000-01-01T12:00Z",
        "0001-01-01T00:00:00Z", "0001-01-01T00:00:00+00:01", "0001-01-01T00:00:00-14:00",
        "9999-12-31T23:59:59.9999999Z", "9999-12-31T23:59:59-00:01", "9999-12-31T10:00:00+14:00",
        "2026-01-02T24:00", "2026-01-02T23:60", "2026-01-02T23:59:60", "2026-01-02t03:04:05z",
        "2026-01-02t03:04:05Z", "2026-01-02T03:04:05z",
        "2026-01-02 03:04:05", "2026-1-02", "2026-01-02T03", "+2026-01-02", " 2026-01-02",
        "2026-01-02T03:04:05,5Z", "2026-01-02T03:04:05Zx", "tomorrow", "",
        "\\u0032026-01-02", "2026\\u002D01-02T03:04:05Z", "\\ud800",
    ];

    private static IEnumerable<(string, string)> EnumValues(JsonArray members)
    {
        // A nonzero first member tells combined names from the last one alone.
        string first = (string)members[1]![0]!;
        string last = (string)members[^1]![0]!;
        int lastValue = (int)members[^1]![1]!;
        return
        [
            ("a name", "'" + last + "'"), ("a lower-case name", "'" + last.ToLowerInvariant() + "'"),
            ("an upper-case name", "'" + last.ToUpperInvariant() + "'"),
            ("a padded name", "' \\t" + last + "\\u00a0\\u3000'"), ("an escaped name", "'\\u" + ((int)last[0]).ToString("x4") + last[1..] + "'"),
            ("joined names", "'" + first + ", " + last + "'"), ("a trailing comma", "'" + last + ",'"),
            ("a trailing comma and space", "'" + last + " , '"), ("two trailing commas", "'" + last + ",,'"),
            ("a leading comma", "'," + last + "'"), ("an empty part", "'" + first + ",," + last + "'"),
            ("a name and a number", "'" + last + ",1'"), ("a trailing null", "'" + last + "\\u0000'"),
            ("a zero-width space", "'\\u200b" + last + "'"), ("a Kelvin sign", "'\\u212a" + last + "'"),
            ("a dotless i", "'" + last.Replace('i', '\u0131') + "'"),
            ("text of the last value", "'" + lastValue + "'"), ("padded text of a value", "' +1 '"),
            ("text of an undefined value", "'99'"), ("negative text", "'-1'"), ("text with leading zeros", "'0001'"),
            ("text out of range", "'2147483648'"), ("text of the smallest value", "'-2147483648'"),
            ("a plus sign", "'+'"), ("a minus sign", "'-'"),
            ("a no-break space before a digit", "'\\u00a01'"), ("text of a fraction", "'1.0'"),
            ("hexadecimal text", "'0x1'"), ("full-width digit text", "'\uFF11'"),
            ("a number and a name", "'1," + last + "'"), ("an undefined name", "'Purple'"), ("empty text", "''"),
            ("white space", "' '"), ("a comma", "','"), ("a lone surrogate", "'\\ud800'"),
            ("the last value", lastValue.ToString()), ("an undefined value", "99"), ("-1", "-1"), ("-0", "-0"),
            ("1.0", "1.0"), ("1e0", "1e0"), ("2147483648", "2147483648"), ("-2147483648", "-2147483648"),
        ];
    }

    private static IEnumerable<(string, string)> ConverterValues(string converter, JsonArray members)
    {
        string last = (string)members[^1]![0]!;
        var values = new List<(string, string)>
        {
            ("a name", "'" + last + "'"), ("a lower-case name", "'" + last.ToLowerInvariant() + "'"),
            ("a padded name", "' " + last + " '"), ("an undefined name", "'Future'"), ("empty text", "''"),
            ("joined names", "'" + (string)members[1]![0]! + "," + last + "'"), ("a trailing comma", "'" + last + ",'"),
            ("text of a value", "'1'"), ("text with a trailing null", "'1\\u0000'"), ("a lone surrogate", "'\\ud800'"),
            ("a surrogate pair", "'\\ud83d\\ude00'"), ("an undefined value", "99"), ("1.5", "1.5"),
            ("2147483648", "2147483648"), ("1e999", "1e999"), ("-0", "-0"),
        };
        if (converter == "PrimaryNavigationItemJsonConverter")
        {
            values.AddRange([
                ("an undefined identifier", "'FutureItem'"), ("an underscore identifier", "'_future_2'"),
                ("a non-ASCII identifier", "'\u00DCnknown'"), ("a CJK identifier", "'\u4E2D\u6587'"),
                ("an identifier with a non-ASCII digit", "'x\u0663'"), ("an identifier with a combining mark", "'x\u0301'"),
                ("a supplementary letter", "'\\ud835\\udc00'"), ("a leading digit", "'9lives'"),
                ("an inner space", "'a b'"), ("a padded undefined identifier", "'\\u00a0Future\\t'"),
                ("a hyphen", "'a-b'"), ("a defined name and an undefined one", "'" + last + ",Future'"),
                ("a zero-width space identifier", "'a\\u200b'")]);
        }
        return values;
    }

    private static async Task<JsonObject> RecordAsync(string directory, Row row)
    {
        string path = Path.Combine(directory, "preferences.json");
        File.Delete(path);
        if (row.Content is not null || row.Bytes is not null)
        {
            await File.WriteAllBytesAsync(path, Bytes(row));
        }

        string load;
        bool thx;
        try
        {
            UiPreferences preferences = await new UiPreferenceStore(path).LoadAsync();
            load = ReferenceEquals(preferences, UiPreferences.Default) ? "default" : "read";
            thx = preferences.ThxAudioIntegrationEnabled;
        }
        catch (Exception exception) when (exception is not OutOfMemoryException)
        {
            load = "throws";
            thx = false;
        }

        UiPreferences? observed = null;
        var source = new SpecialKeyBindingSource(path, _ => { });
        source.PreferencesObserved += preferences => observed = preferences;
        bool read = await source.ReloadIfChangedAsync(force: true, CancellationToken.None);
        var recorded = new JsonObject { ["case"] = row.Name };
        if (row.Bytes is not null)
        {
            recorded["base64"] = Convert.ToBase64String(row.Bytes);
        }
        else
        {
            recorded["content"] = row.Content;
        }
        recorded["bom"] = row.Bom;
        if (row.Size is { } size)
        {
            recorded["size"] = size;
        }
        recorded["load"] = load;
        recorded["thx"] = thx;
        recorded["source"] = read ? "read" : "failed";
        if (read)
        {
            recorded["observedThx"] = observed!.ThxAudioIntegrationEnabled;
            recorded["functionRowBackend"] = (int)source.FunctionRowBackend;
            recorded["snapTapEnabled"] = source.SnapTapEnabled;
            recorded["snapTapBackend"] = (int)source.SnapTapBackend;
            recorded["bindings"] = new JsonArray(Enum.GetValues<SpecialKeySlot>().Select(slot =>
            {
                SpecialKeyAction action = source.GetAction(slot);
                return (JsonNode)new JsonObject { ["kind"] = action.Kind.ToString(), ["value"] = action.Value };
            }).ToArray());
        }
        else
        {
            Assert.Null(observed);
        }
        return recorded;
    }

    private static byte[] Bytes(Row row)
    {
        byte[] content = row.Bytes ?? Encoding.UTF8.GetBytes(row.Content!);
        byte[] bom = row.Bom ? [0xEF, 0xBB, 0xBF] : [];
        if (row.Size is not { } size)
        {
            return [.. bom, .. content];
        }

        string text = row.Content!;
        int padding = size - bom.Length - Encoding.UTF8.GetByteCount(text) + "PAD".Length;
        return [.. bom, .. Encoding.UTF8.GetBytes(text.Replace("PAD", new string('x', padding)))];
    }
}
