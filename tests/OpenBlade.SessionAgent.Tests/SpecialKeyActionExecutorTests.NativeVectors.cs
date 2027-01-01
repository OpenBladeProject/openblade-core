using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's special-key decisions are pinned against managed.
// Every row replays the real managed code: the shortcut parser, the binding
// normalization and driver-mode rule, the binding file read through
// UiPreferenceStore and SpecialKeyBindingSource, the action executor, the
// low-level suppression state, the Raw Input state and the Fn-layer HID
// decoders. The Rust domain and Agent tests read the same file and name every
// row where native deliberately differs.
public sealed partial class SpecialKeyActionExecutorTests
{
    private const string NativeVectors = "special-keys-vectors.json";
    private const string RegenerateNativeVectors = "OPENBLADE_REGENERATE_NATIVE_SPECIAL_KEY_VECTORS";

    private const string NativeComment =
        "Recorded by SpecialKeyActionExecutorTests.NativeVectors; "
        + "regenerate with OPENBLADE_REGENERATE_NATIVE_SPECIAL_KEY_VECTORS set to this directory. "
        + "shortcut: SpecialKeyShortcutParser.Parse. binding: SpecialKeyBindingDefaults.Normalize, "
        + "OverridesDefaultBehavior and SpecialKeyBindingSource.ShouldHandleInDriverMode per slot. "
        + "preference: the bindings SpecialKeyBindingSource reads from a file holding the text. "
        + "plan: the effects SpecialKeyActionExecutor.ExecuteAsync makes for a bound slot. "
        + "lighting: the override CycleLightingEffect sends for a status, as the managed codec writes it. "
        + "edge: SpecialKeyKeyboardSuppressionState over one device. raw: SpecialKeyRawKeyboardState. "
        + "hid: RazerBladeSpecialKeyRawHidInput. defaultKey: Rz09_0581DefaultLaptopKeyRawHidInput. "
        + "override: WindowsReactiveKeyboardSource.ShouldOverrideSpecialKey.";

    private static readonly SpecialKeySlot[] AllSlots = Enum.GetValues<SpecialKeySlot>();

    [Fact]
    public async Task NativeVectors_MatchManagedSpecialKeyDecisions()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeVectors);
        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, NativeVectors)
            : Path.Combine(output, NativeVectors);
        string[] sections =
            ["shortcut", "binding", "preference", "plan", "lighting", "edge", "raw", "hid", "defaultKey", "override"];
        var recorded = new JsonObject { ["comment"] = NativeComment };
        recorded["shortcut"] = NativeShortcutRows();
        recorded["binding"] = NativeBindingRows();
        recorded["preference"] = await NativePreferenceRowsAsync();
        recorded["plan"] = await NativePlanRowsAsync();
        recorded["lighting"] = await NativeLightingRowsAsync();
        recorded["edge"] = NativeEdgeRows();
        recorded["raw"] = NativeRawRows();
        recorded["hid"] = NativeHidRows();
        recorded["defaultKey"] = NativeDefaultKeyRows();
        recorded["override"] = NativeOverrideRows();

        var text = new StringBuilder("{\n\"comment\":").Append(recorded["comment"]!.ToJsonString());
        foreach (string section in sections)
        {
            text.Append(",\n\"").Append(section).Append("\":[\n")
                .AppendJoin(",\n", recorded[section]!.AsArray().Select(row => row!.ToJsonString(NativeJson)))
                .Append("\n]");
        }

        text.Append("\n}\n");
        if (!string.IsNullOrEmpty(output))
        {
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }

        JsonNode expected = JsonNode.Parse(File.ReadAllText(path))!;
        JsonNode actual = JsonNode.Parse(text.ToString())!;
        foreach (string section in sections)
        {
            JsonArray want = expected[section]!.AsArray();
            JsonArray got = actual[section]!.AsArray();
            Assert.Equal(want.Count, got.Count);
            for (int index = 0; index < want.Count; index++)
            {
                Assert.True(
                    JsonNode.DeepEquals(want[index], got[index]),
                    $"{section}[{index}] {want[index]!["name"]}: {got[index]!.ToJsonString(NativeJson)}");
            }
        }

        Assert.True(JsonNode.DeepEquals(expected["comment"], actual["comment"]));
    }

    // Rows are written one per line and the text keeps its control characters
    // escaped, so the file reads the same in every editor.
    private static readonly JsonSerializerOptions NativeJson = new()
    {
        Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
    };

    private static JsonNode? Text(string? value) => value is null ? null : JsonValue.Create(value);

    private static JsonArray ShortcutRowsFor(IEnumerable<string> values)
    {
        var rows = new JsonArray();
        foreach (string value in values)
        {
            JsonNode? expect;
            try
            {
                (ushort key, ushort[] modifiers) = SpecialKeyShortcutParser.Parse(value);
                expect = new JsonObject
                {
                    ["key"] = key,
                    ["modifiers"] = new JsonArray(modifiers.Select(m => (JsonNode?)JsonValue.Create((int)m)).ToArray()),
                };
            }
            catch (FormatException)
            {
                expect = null;
            }

            rows.Add(new JsonObject { ["name"] = value, ["value"] = value, ["expect"] = expect });
        }

        return rows;
    }

    private static JsonArray NativeShortcutRows() => ShortcutRowsFor(
    [
        "Ctrl+Shift+M", "ctrl+alt+delete", "Control+Win+Left", "Windows+Alt+Right", " Win + Esc ",
        "Alt+F12", "F1", "f24", "F25", "F0", "F 5", "F05", "F005", "F+5", "F-5", "F5 ", " F5",
        "F5\0", "F\u0660", "F1\u0662", "\u001cF5\u001d", "\u00a0F5\u00a0", "F\u20285",
        "Page Up", "PageDown", "page  up", "Print Screen", "PrintScreen", "Backspace", "Tab", "Enter",
        "Esc", "Escape", "Space", "Home", "End", "Insert", "Delete", "Up", "Down", "Left", "Right",
        "1", "a", "Z", "0", "AB", "\u0131", "\u017F", "\u212A", "\u00e9",
        "\u0131nsert", "\u017Fpace", "\u212Aey", "Ctrl+\u017F", "\u017Fhift+A", "Ctrl+\u0131",
        "Ctrl+Ctrl+A", "Ctrl+Shift+Alt+Win+A", "Ctrl+Shift+Alt+Win+Ctrl+A", "A+B", "Ctrl+Shift+Ctrl+A",
        "", " ", "+", "++", "Ctrl+", "+Ctrl+A", "Ctrl+ +A", "Ctrl", "Shift", "Win", "Banana+M",
        "Ctrl+Nope", "Ctrl+Ctrl", "Ctrl+Shift", "Control", "Windows+",
        "Ctrl+Shift+Alt+Win+A+B", "Ctrl+A+B+C+D+E", "Ctrl+Alt+Shift+Win+Tab",
        "\tCtrl\t+\tA\t", "Ctrl+A\u2003", "\ud83d\ude00", "A\ud83d\ude00",
    ]);

    private static JsonObject ActionRow(string name, int kind, string? value)
    {
        var action = new SpecialKeyAction((SpecialKeyActionKind)kind, value);
        SpecialKeyAction normalized = SpecialKeyBindingDefaults.Normalize(action);
        var driver = new JsonArray();
        foreach (SpecialKeySlot slot in AllSlots)
        {
            driver.Add(SpecialKeyBindingSource.ShouldHandleInDriverMode(slot, action));
        }

        return new JsonObject
        {
            ["name"] = name,
            ["kind"] = kind,
            ["value"] = Text(value),
            ["expect"] = new JsonObject
            {
                ["kind"] = Enum.IsDefined(normalized.Kind) ? normalized.Kind.ToString() : "Default",
                ["value"] = Text(normalized.Value),
                ["overrides"] = SpecialKeyBindingDefaults.OverridesDefaultBehavior(action),
                ["driver"] = driver,
            },
        };
    }

    private static JsonArray NativeBindingRows()
    {
        var rows = new JsonArray();
        foreach (SpecialKeyActionKind kind in Enum.GetValues<SpecialKeyActionKind>())
        {
            rows.Add(ActionRow($"{kind}/no value", (int)kind, null));
            rows.Add(ActionRow($"{kind}/blank value", (int)kind, " \t "));
            string value = kind switch
            {
                SpecialKeyActionKind.KeyboardShortcut => "Ctrl+Alt+K",
                SpecialKeyActionKind.OpenWebsite => "https://example.com/a?b=c#d",
                SpecialKeyActionKind.LaunchApplication => "notepad.exe",
                SpecialKeyActionKind.TypeText => "hello",
                _ => "ignored",
            };
            rows.Add(ActionRow($"{kind}/value", (int)kind, $"  {value}\n"));
        }

        rows.Add(ActionRow("undefined kind", 99, "x"));
        rows.Add(ActionRow("negative kind", -1, "x"));
        rows.Add(ActionRow("shortcut/invalid", (int)SpecialKeyActionKind.KeyboardShortcut, "Banana"));
        rows.Add(ActionRow("shortcut/no key", (int)SpecialKeyActionKind.KeyboardShortcut, "Ctrl+"));
        rows.Add(ActionRow(
            "text/over 250",
            (int)SpecialKeyActionKind.TypeText,
            new string('a', 249) + "bc"));
        rows.Add(ActionRow(
            "text/250 then spaces",
            (int)SpecialKeyActionKind.TypeText,
            new string('a', 250) + "   "));
        rows.Add(ActionRow(
            "text/cut inside a pair",
            (int)SpecialKeyActionKind.TypeText,
            new string('a', 249) + "\ud83d\ude00"));
        rows.Add(ActionRow(
            "launch/over 2048",
            (int)SpecialKeyActionKind.LaunchApplication,
            new string('b', 2047) + "cd"));
        rows.Add(ActionRow(
            "website/over 2048",
            (int)SpecialKeyActionKind.OpenWebsite,
            "https://example.com/" + new string('p', 2040)));
        foreach (string address in new[]
        {
            "http://a", "HTTP://EXAMPLE.COM", "https://", "https://x", "https:// x", "https://exa mple.com",
            "http:///x", "https://user@host", "https://user:pw@host:8080/p", "https://:80", "https://@",
            "https://[::1]/", "https://[::1", "https://1.2.3.4", "https://localhost:99999",
            "https://exa\u00e9mple.com", "https://-.com", "https://a..b", "https://a/b c", "https://a\u0001b",
            "ftp://example.com", "file:///c:/x", "mailto:a@b.c", "javascript:alert(1)", "example.com",
            "//example.com", "/path", "http:example.com", "http:/example.com", "https:\\\\example.com",
            "https://example.com:abc", "https://%41.com", "https://a?b", "https://a#b", "https://?x",
            "https://#x", "https://./x", "https://exa_mple.com", "https://exa!mple.com", "https://a.b.c.d.e",
            "\thttps://tab.example\t", "https://example.com\u00a0", "https://\u00a0example.com",
        })
        {
            rows.Add(ActionRow(
                $"website/{address}",
                (int)SpecialKeyActionKind.OpenWebsite,
                address));
        }

        return rows;
    }

    private static async Task<JsonArray> NativePreferenceRowsAsync()
    {
        var rows = new JsonArray();
        string[] files =
        [
            "{}", "[]", "null", "1", "\"x\"", "", " ", "{", "{}}", "{\"specialKeyBindings\":null}",
            "{\"specialKeyBindings\":[]}", "{\"specialKeyBindings\":{}}", "{\"specialKeyBindings\":1}",
            "{\"specialKeyBindings\":\"x\"}", "{\"SPECIALKEYBINDINGS\":[{\"slot\":\"M2\",\"action\":{\"kind\":\"Disabled\"}}]}",
            "\ufeff{\"specialKeyBindings\":[{\"slot\":\"M2\",\"action\":{\"kind\":\"Disabled\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M2\",\"action\":{\"kind\":\"Disabled\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"m2\",\"action\":{\"kind\":\"disabled\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M3\",\"action\":{\"kind\":\"KeyboardShortcut\",\"value\":\"  Ctrl+M \"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":1,\"action\":{\"kind\":1}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"1\",\"action\":{\"kind\":\"1\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\" 1\",\"action\":{\"kind\":\" 1 \"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"+1\",\"action\":{\"kind\":\"+1\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":1.0,\"action\":{\"kind\":1}}]}",
            "{\"specialKeyBindings\":[{\"slot\":1,\"action\":{\"kind\":1.0}}]}",
            "{\"specialKeyBindings\":[{\"slot\":1,\"action\":{\"kind\":1e0}}]}",
            "{\"specialKeyBindings\":[{\"slot\":9,\"action\":{\"kind\":1}}]}",
            "{\"specialKeyBindings\":[{\"slot\":-1,\"action\":{\"kind\":1}}]}",
            "{\"specialKeyBindings\":[{\"slot\":4294967297,\"action\":{\"kind\":1}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M9\",\"action\":{\"kind\":\"Disabled\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M1,M2\",\"action\":{\"kind\":\"Disabled\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":\"Default,Disabled\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":\"Default,Nope\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":\"\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"\",\"action\":{\"kind\":\"Disabled\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":99}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":\"99\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":\"Nope\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":null}}]}",
            "{\"specialKeyBindings\":[{\"slot\":null,\"action\":{\"kind\":1}}]}",
            "{\"specialKeyBindings\":[{\"slot\":true,\"action\":{\"kind\":1}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":[]}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":{}}}]}",
            "{\"specialKeyBindings\":[{\"action\":{\"kind\":\"Disabled\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M4\"}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M4\",\"action\":null}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M4\",\"action\":{}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M4\",\"action\":[]}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M4\",\"action\":\"Disabled\"}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M4\",\"action\":{\"kind\":\"TypeText\",\"value\":null}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M4\",\"action\":{\"kind\":\"TypeText\",\"value\":1}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M4\",\"action\":{\"kind\":\"TypeText\",\"value\":true}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M4\",\"action\":{\"kind\":\"TypeText\",\"value\":\"\\u00e9\\ud83d\\ude00\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M4\",\"action\":{\"kind\":\"TypeText\",\"VALUE\":\"x\",\"extra\":1}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M4\",\"action\":{\"kind\":\"Disabled\"}},{\"slot\":\"M4\",\"action\":{\"kind\":\"TypeText\",\"value\":\"later\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M5\",\"action\":{\"kind\":\"Disabled\"}},null]}",
            "{\"specialKeyBindings\":[null]}",
            "{\"specialKeyBindings\":[1]}",
            "{\"specialKeyBindings\":[[]]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":\"Disabled\"}}],\"specialKeyBindings\":[{\"slot\":\"M2\",\"action\":{\"kind\":\"Disabled\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":\"Disabled\"}}],\"SpecialKeyBindings\":[{\"slot\":\"M2\",\"action\":{\"kind\":\"Disabled\"}}]}",
            "{\"snapTapEnabled\":\"yes\",\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":\"Disabled\"}}]}",
            "{\"snapTapBackend\":true,\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":\"Disabled\"}}]}",
            "{\"unrelated\":{\"deep\":[1,2,3]},\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":\"Disabled\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":\"Disabled\"}}],}",
            "{\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":\"Disabled\"}},]}",
            "// c\n{\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":\"Disabled\"}}]}",
            "{\"specialKeyBindings\":[{\"slot\":\"M1\",\"action\":{\"kind\":\"Disabled\"}}]} x",
        ];
        for (int index = 0; index < files.Length; index++)
        {
            rows.Add(await PreferenceRowAsync($"file {index}", files[index]));
        }

        rows.Add(await PreferenceRowAsync("no file", null));
        return rows;
    }

    private static async Task<JsonObject> PreferenceRowAsync(string name, string? file)
    {
        string directory = Path.Combine(
            Path.GetTempPath(),
            "OpenBlade.SessionAgent.Tests",
            Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(directory);
        try
        {
            string path = Path.Combine(directory, "preferences.json");
            if (file is not null)
            {
                await File.WriteAllTextAsync(
                    path,
                    file,
                    new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            }

            var errors = new List<Exception>();
            var source = new SpecialKeyBindingSource(path, errors.Add);
            bool loaded = await source.ReloadIfChangedAsync(force: true, CancellationToken.None);
            JsonNode expect;
            if (!loaded)
            {
                expect = "Unreadable";
            }
            else
            {
                var actions = new JsonArray();
                foreach (SpecialKeySlot slot in AllSlots)
                {
                    SpecialKeyAction action = source.GetAction(slot);
                    actions.Add(new JsonObject
                    {
                        ["kind"] = action.Kind.ToString(),
                        ["value"] = Text(action.Value),
                    });
                }

                expect = actions;
            }

            return new JsonObject { ["name"] = name, ["file"] = Text(file), ["expect"] = expect };
        }
        finally
        {
            Directory.Delete(directory, recursive: true);
        }
    }

    private static async Task<JsonArray> NativePlanRowsAsync()
    {
        var rows = new JsonArray();
        foreach (SpecialKeySlot slot in AllSlots)
        {
            foreach (SpecialKeyActionKind kind in Enum.GetValues<SpecialKeyActionKind>())
            {
                string? value = kind switch
                {
                    SpecialKeyActionKind.KeyboardShortcut => "Ctrl+Shift+M",
                    SpecialKeyActionKind.OpenWebsite => "https://example.com",
                    SpecialKeyActionKind.LaunchApplication => "notepad.exe",
                    SpecialKeyActionKind.TypeText => "hi",
                    _ => null,
                };
                rows.Add(await PlanRowAsync(slot, kind, value, gamingModeEnabled: false));
                if (kind == SpecialKeyActionKind.ToggleGamingMode
                    || (kind == SpecialKeyActionKind.Default && slot == SpecialKeySlot.M3))
                {
                    rows.Add(await PlanRowAsync(slot, kind, value, gamingModeEnabled: true));
                    rows.Add(await PlanRowAsync(slot, kind, value, gamingModeEnabled: null));
                }

                if (value is not null)
                {
                    rows.Add(await PlanRowAsync(slot, kind, null, gamingModeEnabled: false));
                    rows.Add(await PlanRowAsync(slot, kind, "   ", gamingModeEnabled: false));
                }
            }
        }

        return rows;
    }

    private static async Task<JsonObject> PlanRowAsync(
        SpecialKeySlot slot,
        SpecialKeyActionKind kind,
        string? value,
        bool? gamingModeEnabled)
    {
        var log = new List<string>();
        var action = new SpecialKeyAction(kind, value);
        var executor = new SpecialKeyActionExecutor(
            new FixedBindings(slot, action),
            new LoggingServiceClient(log, gamingModeEnabled),
            new LoggingInputSender(log));
        string? failure = null;
        try
        {
            await executor.ExecuteAsync(slot, CancellationToken.None);
        }
        catch (Exception exception)
        {
            failure = exception.Message;
        }

        return new JsonObject
        {
            ["name"] = $"{slot}/{kind}/{value ?? "null"}/{gamingModeEnabled?.ToString() ?? "unreported"}",
            ["slot"] = slot.ToString(),
            ["kind"] = kind.ToString(),
            ["value"] = Text(value),
            ["gamingMode"] = gamingModeEnabled,
            ["expect"] = new JsonObject
            {
                ["effects"] = new JsonArray(log.Select(entry => (JsonNode?)JsonValue.Create(entry)).ToArray()),
                ["failure"] = Text(failure),
            },
        };
    }

    // The settings as a status carries them.
    private static readonly JsonSerializerOptions NativeWeb = new(JsonSerializerDefaults.Web);

    // The value member of the managed codec's setLightingOverride request.
    private static async Task<JsonNode?> WireOverrideAsync(ManualOverride<LightingSettings>? value)
    {
        using var stream = new MemoryStream();
        await IpcMessageCodec.WriteRequestAsync(
            stream,
            new SetLightingOverrideRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid(), value),
            CancellationToken.None);
        return JsonNode.Parse(stream.ToArray().AsSpan(sizeof(int)))!["value"]?.DeepClone();
    }

    private static async Task<JsonArray> NativeLightingRowsAsync()
    {
        var color = new RgbColor(10, 20, 30);
        LightingEffect[] effects = Enum.GetValues<LightingEffect>();
        LightingSettings lit = LightingSettingsFactory.Static(color, 65);
        var cases = new List<(string Name, LightingEffect[]? Supported, LightingSettings Current)>();
        foreach (LightingEffect effect in effects)
        {
            // Every effect follows some other one, with a color and a brightness and without.
            cases.Add(($"after {effect}", effects, lit with { Effect = effect }));
            cases.Add(($"after dark {effect}", effects, LightingSettingsFactory.Off() with { Effect = effect }));
        }

        cases.AddRange(
        [
            ("no capability", null, lit),
            ("no effect", [], lit),
            ("only Sequence", [LightingEffect.Sequence], lit),
            ("only the current effect", [LightingEffect.Static], lit),
            ("the last supported effect", [LightingEffect.Static, LightingEffect.Wave], lit with { Effect = LightingEffect.Wave }),
            ("an effect that is not supported", [LightingEffect.Wave, LightingEffect.Fire], lit),
            ("an undefined current effect", [LightingEffect.Wave, LightingEffect.Fire], lit with { Effect = (LightingEffect)99 }),
            ("a logo mode", effects, lit with { LogoMode = LogoLightingMode.Breathing }),
            ("independent brightness", effects, lit with { IndependentControls = new(Brightness: 70) }),
            ("independent dark brightness", effects, lit with { IndependentControls = new(Brightness: 0) }),
            ("independent logo mode", effects, lit with
            {
                LogoMode = LogoLightingMode.Static,
                IndependentControls = new(LogoMode: LogoLightingMode.Off, TouchpadStatusIndicatorEnabled: true),
                ControlsKeyboardEffect = true,
            }),
            ("to Off with a logo mode", [LightingEffect.Off], lit with { LogoMode = LogoLightingMode.Off }),
        ]);
        var rows = new JsonArray();
        foreach ((string name, LightingEffect[]? supported, LightingSettings current) in cases)
        {
            var log = new List<string>();
            var client = new LoggingServiceClient(log, gamingModeEnabled: null)
            {
                Capabilities = DeviceCapabilities.Unavailable() with
                {
                    LightingEffects = supported is null ? null! : new HashSet<LightingEffect>(supported),
                },
                CurrentLighting = current,
            };
            var executor = new SpecialKeyActionExecutor(
                new FixedBindings(SpecialKeySlot.M1, new(SpecialKeyActionKind.CycleLightingEffect)),
                client,
                new LoggingInputSender(log));
            string? failure = null;
            try
            {
                await executor.ExecuteAsync(SpecialKeySlot.M1, CancellationToken.None);
            }
            catch (Exception exception)
            {
                failure = exception.GetType().Name;
            }

            rows.Add(new JsonObject
            {
                ["name"] = name,
                ["effects"] = supported is null
                    ? null
                    : new JsonArray(supported.Select(effect => (JsonNode?)JsonValue.Create((int)effect)).ToArray()),
                ["current"] = JsonSerializer.SerializeToNode(current, NativeWeb),
                ["expect"] = new JsonObject
                {
                    ["calls"] = new JsonArray(log.Select(entry => (JsonNode?)JsonValue.Create(entry)).ToArray()),
                    ["failure"] = Text(failure),
                    ["override"] = client.LightingOverride is null
                        ? null
                        : Text((await WireOverrideAsync(client.LightingOverride))!.ToJsonString()),
                },
            });
        }

        return rows;
    }

    private sealed class LoggingInputSender(List<string> log) : ISpecialKeyInputSender
    {
        public void SendKeyboardShortcut(string shortcut) => log.Add($"SendKeyboardShortcut:{shortcut}");

        public void SendText(string text) => log.Add($"SendText:{text}");

        public void SendMouseAction(SpecialKeyActionKind action) => log.Add($"SendMouseAction:{action}");

        public void SendMediaAction(SpecialKeyActionKind action) => log.Add($"SendMediaAction:{action}");

        public void ToggleMicrophoneMute() => log.Add("ToggleMicrophoneMute");

        public void Launch(string target, bool requireWebAddress) =>
            log.Add($"Launch:{target}:{requireWebAddress}");
    }

    private sealed class LoggingServiceClient(List<string> log, bool? gamingModeEnabled)
        : OpenBlade.Testing.UnavailableServiceClient
    {
        public DeviceCapabilities? Capabilities { get; init; }
        public LightingSettings? CurrentLighting { get; init; }
        public ManualOverride<LightingSettings>? LightingOverride { get; private set; }

        public override Task<ControlOperationResult> CyclePerformanceShortcutAsync(
            PerformanceShortcutSource source,
            CancellationToken token)
        {
            log.Add($"CyclePerformanceShortcut:{source}");
            return Task.FromResult(new ControlOperationResult(ControlOperationStatus.Applied, "Applied."));
        }

        public override Task<ServiceStatusSnapshot> GetStatusAsync(CancellationToken token)
        {
            log.Add("GetStatus");
            ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
            return Task.FromResult(new ServiceStatusSnapshot(
                Revision: 1,
                DeviceVerified: true,
                WritesBlocked: false,
                PotentialControllers: [],
                ControllerDetectionWarning: null,
                ExternalChanges: [],
                Message: "Ready",
                Capabilities: Capabilities ?? DeviceCapabilities.Unavailable(),
                ConfirmedState: null,
                Profiles: profiles,
                DesiredState: new DesiredDeviceState(
                    new ResolvedSetting<PerformancePreset>(
                        profiles.PluggedIn.Performance,
                        SettingValueSource.PowerProfile),
                    new ResolvedSetting<FanMode>(
                        profiles.PluggedIn.Fans,
                        SettingValueSource.PowerProfile),
                    new ResolvedSetting<LightingSettings>(
                        CurrentLighting ?? profiles.PluggedIn.Lighting,
                        SettingValueSource.PowerProfile),
                    new DesiredBatteryState(profiles.BatteryPolicy, true, false)),
                ActivePowerSource: PowerSource.PluggedIn,
                LiveReadings: null,
                PerformanceOverride: null,
                FanOverride: null,
                LightingOverride: null,
                FullChargeOverride: false,
                GamingModeEnabled: gamingModeEnabled));
        }

        public override Task<ControlOperationResult> ApplyOneShotLaptopControlAsync(
            ApplyOneShotLaptopControl value,
            CancellationToken token)
        {
            log.Add($"ApplyOneShotLaptopControl:{value.Control}:{value.Enabled}");
            return Task.FromResult(new ControlOperationResult(ControlOperationStatus.Applied, "Applied."));
        }

        public override Task<ControlOperationResult> SetLightingOverrideAsync(
            ManualOverride<LightingSettings>? value,
            CancellationToken token)
        {
            log.Add("SetLightingOverride");
            LightingOverride = value;
            return Task.FromResult(new ControlOperationResult(ControlOperationStatus.Applied, "Applied."));
        }
    }

    private static readonly RazerBladeInputDeviceKind[] NativeDevices =
    [
        RazerBladeInputDeviceKind.Rz09_0581,
        RazerBladeInputDeviceKind.Rz09_0528,
        RazerBladeInputDeviceKind.Rz09_0484,
        RazerBladeInputDeviceKind.Rz09_0530,
        RazerBladeInputDeviceKind.Rz09_0529,
        RazerBladeInputDeviceKind.Unsupported,
    ];

    private static JsonArray SlotNames(IEnumerable<SpecialKeySlot> slots) =>
        new(slots.Select(slot => (JsonNode?)JsonValue.Create(slot.ToString())).ToArray());

    private sealed record EdgeStep(
        uint Key,
        bool Down,
        bool Fn,
        SpecialKeySlot[] Admitted,
        SpecialKeySlot[] Overrides);

    private static JsonArray NativeOverrideRows()
    {
        var rows = new JsonArray();
        foreach (RazerBladeInputDeviceKind device in NativeDevices)
        {
            foreach (SpecialKeySlot slot in AllSlots)
            {
                foreach (bool configured in new[] { false, true })
                {
                    rows.Add(new JsonObject
                    {
                        ["name"] = $"{device}/{slot}/{(configured ? "configured" : "default")}",
                        ["device"] = device.ToString(),
                        ["slot"] = slot.ToString(),
                        ["configured"] = configured,
                        ["expect"] = WindowsReactiveKeyboardSource.ShouldOverrideSpecialKey(device, slot, configured),
                    });
                }
            }
        }

        return rows;
    }

    private static JsonArray NativeEdgeRows()
    {
        const uint Up = SpecialKeyKeyboardSuppressionState.VirtualKeyPageUp;
        const uint Down = SpecialKeyKeyboardSuppressionState.VirtualKeyPageDown;
        SpecialKeySlot[] both = [SpecialKeySlot.M1, SpecialKeySlot.M2];
        SpecialKeySlot[] none = [];
        (string Name, EdgeStep[] Steps)[] cases =
        [
            ("press and release", [new(Up, true, true, both, both), new(Up, false, true, both, both)]),
            ("press without Fn passes", [new(Up, true, false, both, both), new(Up, false, false, both, both)]),
            ("not admitted passes", [new(Up, true, true, none, both), new(Up, false, true, none, both)]),
            ("no override passes", [new(Up, true, true, both, none), new(Up, false, true, both, none)]),
            ("only M2 admitted", [new(Up, true, true, [SpecialKeySlot.M2], both), new(Down, true, true, [SpecialKeySlot.M2], both)]),
            ("repeat keeps the latch", [new(Up, true, true, both, both), new(Up, true, true, both, both), new(Up, true, true, both, both), new(Up, false, true, both, both)]),
            ("Fn released mid-press keeps the latch", [new(Up, true, true, both, both), new(Up, true, false, none, none), new(Up, false, false, none, none)]),
            ("pass-through latch survives a later admission", [new(Up, true, false, both, both), new(Up, true, true, both, both), new(Up, false, true, both, both)]),
            ("a new press decides again", [new(Up, true, true, none, both), new(Up, false, true, none, both), new(Up, true, true, both, both), new(Up, false, true, both, both)]),
            ("release without press", [new(Up, false, true, both, both)]),
            ("two keys at once", [new(Up, true, true, both, both), new(Down, true, true, both, both), new(Up, false, true, both, both), new(Down, false, true, both, both)]),
            ("other keys pass", [new(0x41, true, true, both, both), new(0x41, false, true, both, both), new(0x23, true, true, both, both)]),
        ];
        var rows = new JsonArray();
        foreach (RazerBladeInputDeviceKind device in NativeDevices)
        {
            foreach ((string name, EdgeStep[] steps) in cases)
            {
                var state = new SpecialKeyKeyboardSuppressionState();
                var steps_ = new JsonArray();
                var expect = new JsonArray();
                foreach (EdgeStep step in steps)
                {
                    steps_.Add(new JsonObject
                    {
                        ["vk"] = step.Key,
                        ["down"] = step.Down,
                        ["fn"] = step.Fn,
                        ["admitted"] = SlotNames(step.Admitted),
                        ["overrides"] = SlotNames(step.Overrides),
                    });
                    bool suppress = state.ShouldSuppress(
                        step.Key,
                        step.Down,
                        step.Fn,
                        device,
                        step.Admitted.Contains,
                        step.Overrides.Contains,
                        out SpecialKeySlot? triggered);
                    expect.Add(new JsonObject
                    {
                        ["suppress"] = suppress,
                        ["trigger"] = Text(triggered?.ToString()),
                    });
                }

                rows.Add(new JsonObject
                {
                    ["name"] = $"{device}/{name}",
                    ["device"] = device.ToString(),
                    ["steps"] = steps_,
                    ["expect"] = expect,
                });
            }
        }

        return rows;
    }

    private static JsonArray NativeRawRows()
    {
        const uint Up = SpecialKeyKeyboardSuppressionState.VirtualKeyPageUp;
        const uint Down = SpecialKeyKeyboardSuppressionState.VirtualKeyPageDown;
        (string Name, (uint Key, bool Down, bool Fn)[] Steps)[] cases =
        [
            ("press and release", [(Up, true, true), (Up, false, true)]),
            ("repeat does not trigger again", [(Up, true, true), (Up, true, true), (Up, true, true)]),
            ("without Fn", [(Up, true, false), (Up, false, false)]),
            ("Fn released mid-press re-arms", [(Up, true, true), (Up, true, false), (Up, true, true)]),
            ("two keys", [(Up, true, true), (Down, true, true), (Up, false, true), (Up, true, true)]),
            ("other keys", [(0x41, true, true), (0x23, true, true)]),
        ];
        var rows = new JsonArray();
        foreach (RazerBladeInputDeviceKind device in NativeDevices)
        {
            foreach ((string name, (uint Key, bool Down, bool Fn)[] steps) in cases)
            {
                var pressed = new bool[5];
                var steps_ = new JsonArray();
                var expect = new JsonArray();
                foreach ((uint key, bool down, bool fn) in steps)
                {
                    steps_.Add(new JsonObject { ["vk"] = key, ["down"] = down, ["fn"] = fn });
                    bool trigger = SpecialKeyRawKeyboardState.TryCreateTrigger(
                        device,
                        key,
                        down,
                        fn,
                        pressed,
                        out SpecialKeySlot slot);
                    expect.Add(Text(trigger ? slot.ToString() : null));
                }

                rows.Add(new JsonObject
                {
                    ["name"] = $"{device}/{name}",
                    ["device"] = device.ToString(),
                    ["steps"] = steps_,
                    ["expect"] = expect,
                });
            }
        }

        return rows;
    }

    private static string Hex(byte[] bytes) => Convert.ToHexString(bytes);

    private static JsonArray NativeHidRows()
    {
        const byte FnOn = 0x0A;
        (string Name, string[] Reports)[] cases =
        [
            ("Fn then M3", ["040A03", "040A00"]),
            ("Fn then M4", ["040AD3", "040A00"]),
            ("Fn then M5", ["040AD4", "040A00"]),
            ("M3 held repeats", ["040A03", "040A03", "040A03", "040A00"]),
            ("M3 then M4 without release", ["040A03", "040AD3"]),
            ("Fn released clears", ["040A03", "040003", "040A03"]),
            ("Fn released alone", ["040A00", "040003"]),
            ("unknown usage clears", ["040A03", "040AFF", "040A03"]),
            ("M1 after Fn", ["040A00", "01004B", "010000"]),
            ("M1 with Fn", ["040A03", "040A00", "04" + "0A00", "01004B"]),
            ("Fn held then M1", ["040AFF", "01004B", "010000", "01004E"]),
            ("Fn held then M2", ["040AFF", "01004E", "01004E", "010000", "01004E"]),
            ("keyboard report without Fn", ["01004B", "01004E"]),
            ("Fn then M1 then Fn off", ["040AFF", "01004B", "040000", "01004B"]),
            ("short reports", ["04", "040A", "01", "0100"]),
            ("long report", ["040A03000000000000", "040A00000000000000"]),
            ("other report ids", ["020A03", "030A03", "050A03", "00"]),
            ("Fn value other than A", ["040B03", "040903", "040003"]),
            ("M keys in later slots", ["04000A03", "04D30A", "040AD4D3", "0403D40A", "04D40A"]),
            ("M key before Fn", ["04030A", "040300", "04D40B"]),
            ("snapshot bounds", [
                "04" + new string('0', 122) + "0A03",
                "040AD3" + new string('0', 124),
                "04" + new string('0', 122) + "0AD4",
            ]),
            ("whole sequence", ["040A00", "040AFF", "01004B", "010000", "040A03", "040A00"]),
        ];
        var rows = new JsonArray();
        foreach (RazerBladeInputDeviceKind device in NativeDevices)
        {
            foreach ((string name, string[] reports) in cases)
            {
                bool fn = false;
                var pressed = new bool[5];
                var expect = new JsonArray();
                foreach (string report in reports)
                {
                    bool trigger = RazerBladeSpecialKeyRawHidInput.TryCreateTrigger(
                        device,
                        Convert.FromHexString(report.Length == 0 ? string.Empty : report),
                        ref fn,
                        pressed,
                        out SpecialKeySlot slot);
                    expect.Add(new JsonObject
                    {
                        ["trigger"] = Text(trigger ? slot.ToString() : null),
                        ["fn"] = fn,
                    });
                }

                rows.Add(new JsonObject
                {
                    ["name"] = $"{device}/{name}",
                    ["device"] = device.ToString(),
                    ["reports"] = new JsonArray(reports.Select(report => (JsonNode?)JsonValue.Create(report)).ToArray()),
                    ["expect"] = expect,
                });
            }
        }

        _ = FnOn;
        return rows;
    }

    private static JsonArray NativeDefaultKeyRows()
    {
        (string Name, string[] Reports)[] cases =
        [
            ("game mode", ["040300", "040000", "040300"]),
            ("game mode held", ["040300", "040300", "040300"]),
            ("microphone", ["04D400", "040000", "04D400"]),
            ("microphone held", ["04D400", "04D400"]),
            ("game mode then microphone", ["040300", "04D400", "040300"]),
            ("other report id", ["010300", "0203FF"]),
            ("short", ["0403", "04", ""]),
            ("Fn layer report is not a default", ["040A03", "040AD4"]),
        ];
        var rows = new JsonArray();
        foreach ((string name, string[] reports) in cases)
        {
            bool gaming = false;
            bool microphone = false;
            var expect = new JsonArray();
            foreach (string report in reports)
            {
                bool trigger = Rz09_0581DefaultLaptopKeyRawHidInput.TryCreateTrigger(
                    Convert.FromHexString(report),
                    ref gaming,
                    ref microphone,
                    out SpecialKeySlot slot);
                expect.Add(Text(trigger ? slot.ToString() : null));
            }

            rows.Add(new JsonObject
            {
                ["name"] = name,
                ["reports"] = new JsonArray(reports.Select(report => (JsonNode?)JsonValue.Create(report)).ToArray()),
                ["expect"] = expect,
            });
        }

        return rows;
    }
}
