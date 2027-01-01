using System.Reflection;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.Json.Serialization;
using System.Text.Json.Serialization.Metadata;

namespace OpenBlade.Tray.Tests;

// The native Session Agent validates preferences.json against the binding
// contract System.Text.Json builds for UiPreferences (UiPreferenceStore.LoadAsync)
// and UiInputPreferences (LoadInputPreferencesAsync), so it falls back exactly
// when managed does. This records that contract from the store's own
// serializer options: every member STJ binds, its JSON kind, nullability, enum
// names and values, lists, nested records and the custom converters by name,
// plus the .NET character classes the converters and the enum reader use. Any
// managed change to the contract fails the compare, and a construct the native
// interpreter does not model fails the recording. The Rust Agent embeds the
// file (session_native/ui_preferences). Regenerate with
// OPENBLADE_REGENERATE_UI_PREFERENCE_SCHEMA set to the output directory.
public sealed class UiPreferenceNativeSchemaTests
{
    // The committed file is ui_preferences/schema.json; the test output links it under this name.
    private const string SchemaFile = "ui-preference-schema.json";
    private const string CommittedFile = "schema.json";
    private const string RegenerateVariable = "OPENBLADE_REGENERATE_UI_PREFERENCE_SCHEMA";

    private const string Comment =
        "Recorded by UiPreferenceNativeSchemaTests from UiPreferenceStore.SerializerOptions; "
        + "regenerate with OPENBLADE_REGENERATE_UI_PREFERENCE_SCHEMA set to this directory. "
        + "options: the serializer settings that change binding. trayDashboardSchemaVersion: "
        + "TrayDashboardPreferenceDefaults.CurrentSchemaVersion, above which LoadAsync replaces the "
        + "dashboard with a placeholder. roots: the record each read binds. objects: each record's "
        + "members as STJ binds them (getter-only and ignored properties are skipped). A type is "
        + "boolean, int32 (fromString under AllowReadingFromString), string, dateTimeOffset, enum (by "
        + "name), list (element), object (by name) or converter (a custom converter by class name and "
        + "its enum); nullable types accept null. enums: each member's name, value and the name the "
        + "store's enum converter writes (null for an enum with a custom converter), in declaration order. characters: UTF-16 code unit ranges of char.IsWhiteSpace, "
        + "char.IsLetter and char.IsDigit.";

    // The custom converters the native interpreter ports by hand.
    private static readonly string[] KnownConverters =
    [
        "KeyboardInputBackendJsonConverter",
        "PrimaryNavigationItemJsonConverter",
        "TelemetryChartMetricPreferenceJsonConverter",
    ];

    [Fact]
    public void NativeUiPreferenceSchema_MatchesTheManagedBindingContract()
    {
        JsonObject recorded = Record();
        string text = recorded.ToJsonString(new JsonSerializerOptions { WriteIndented = true }) + "\n";
        string? output = Environment.GetEnvironmentVariable(RegenerateVariable);
        if (!string.IsNullOrEmpty(output))
        {
            File.WriteAllText(Path.Combine(output, CommittedFile), text.ReplaceLineEndings("\n"),
                new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }

        JsonNode committed = JsonNode.Parse(
            File.ReadAllText(Path.Combine(AppContext.BaseDirectory, SchemaFile)))!;
        Assert.True(JsonNode.DeepEquals(committed, recorded),
            "The committed ui-preference-schema.json differs from the managed binding contract; "
            + "regenerate it and update the native interpreter for any new construct.");
    }

    private static JsonObject Record()
    {
        JsonSerializerOptions options = UiPreferenceStore.SerializerOptions;
        // The store's first load or save does the same; only read-only options expose their contract.
        options.MakeReadOnly(populateMissingResolver: true);
        var recorder = new Recorder(options);
        string preferences = recorder.Object(typeof(UiPreferences));
        string input = recorder.Object(typeof(UiInputPreferences));
        return new JsonObject
        {
            ["comment"] = Comment,
            ["options"] = new JsonObject
            {
                ["propertyNameCaseInsensitive"] = options.PropertyNameCaseInsensitive,
                ["numberHandling"] = options.NumberHandling.ToString(),
                ["maxDepth"] = options.MaxDepth == 0 ? 64 : options.MaxDepth,
                ["allowDuplicateProperties"] = options.AllowDuplicateProperties,
                ["unmappedMemberHandling"] = options.UnmappedMemberHandling.ToString(),
                ["respectNullableAnnotations"] = options.RespectNullableAnnotations,
                ["respectRequiredConstructorParameters"] = options.RespectRequiredConstructorParameters,
            },
            ["trayDashboardSchemaVersion"] = TrayDashboardPreferenceDefaults.CurrentSchemaVersion,
            ["roots"] = new JsonObject { ["preferences"] = preferences, ["input"] = input },
            ["objects"] = recorder.Objects,
            ["enums"] = recorder.Enums,
            ["characters"] = new JsonObject
            {
                ["whiteSpace"] = Ranges(char.IsWhiteSpace),
                ["letter"] = Ranges(char.IsLetter),
                ["decimalDigit"] = Ranges(char.IsDigit),
            },
        };
    }

    private static JsonArray Ranges(Func<char, bool> predicate)
    {
        var ranges = new JsonArray();
        int start = -1;
        for (int unit = 0; unit <= 0x10000; unit++)
        {
            bool member = unit <= 0xFFFF && predicate((char)unit);
            if (member && start < 0)
            {
                start = unit;
            }
            else if (!member && start >= 0)
            {
                ranges.Add($"{start:X4}-{unit - 1:X4}");
                start = -1;
            }
        }
        return ranges;
    }

    private sealed class Recorder(JsonSerializerOptions options)
    {
        public JsonObject Objects { get; } = [];

        public JsonObject Enums { get; } = [];

        public string Object(Type type)
        {
            string name = type.Name;
            if (Objects.ContainsKey(name))
            {
                return name;
            }

            JsonTypeInfo info = options.GetTypeInfo(type);
            Assert.Equal(JsonTypeInfoKind.Object, info.Kind);
            Assert.Null(info.PolymorphismOptions);
            Assert.True(info.UnmappedMemberHandling is null or JsonUnmappedMemberHandling.Skip, name);
            Assert.True(info.PreferredPropertyObjectCreationHandling
                is null or JsonObjectCreationHandling.Replace, name);
            Assert.Null(info.NumberHandling);
            Assert.False(type.IsValueType, name);
            var members = new JsonArray();
            Objects[name] = members;
            var names = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (JsonPropertyInfo property in info.Properties)
            {
                // STJ drops the accessors of an ignored property, constructor parameter or not.
                bool ignored = property.Get is null && property.Set is null;
                bool binds = !ignored && (property.Set is not null || property.AssociatedParameter is not null);
                Assert.True(property.ObjectCreationHandling
                    is null or JsonObjectCreationHandling.Replace, $"{name}.{property.Name}");
                if (!binds)
                {
                    // A getter-only or ignored property is skipped unread, as an unknown member.
                    continue;
                }

                Assert.False(property.IsExtensionData, $"{name}.{property.Name}");
                Assert.False(property.IsRequired, $"{name}.{property.Name}");
                Assert.Null(property.NumberHandling);
                Assert.True(names.Add(property.Name), $"{name}.{property.Name} repeats a member name");
                JsonConverter converter = property.CustomConverter
                    ?? options.GetTypeInfo(property.PropertyType).Converter;
                members.Add(new JsonObject
                {
                    ["name"] = property.Name,
                    ["type"] = Describe(property.PropertyType, converter),
                });
            }
            return name;
        }

        private JsonObject Describe(Type type, JsonConverter converter)
        {
            Type? underlying = Nullable.GetUnderlyingType(type);
            bool nullable = !type.IsValueType || underlying is not null;
            Type target = underlying ?? type;
            if (converter.GetType().Assembly != typeof(JsonSerializer).Assembly)
            {
                string converterName = converter.GetType().Name;
                Assert.Contains(converterName, KnownConverters);
                Assert.Null(underlying);
                var described = new JsonObject
                {
                    ["kind"] = "converter",
                    ["converter"] = converterName,
                    ["nullable"] = nullable,
                };
                if (target.IsEnum)
                {
                    described["enum"] = Enum(target);
                }
                return described;
            }

            if (underlying is not null)
            {
                // NullableConverter<T> wraps T's own converter and adds null.
                JsonObject inner = Describe(underlying, options.GetTypeInfo(underlying).Converter);
                inner["nullable"] = true;
                return inner;
            }

            if (target == typeof(bool))
            {
                return new JsonObject { ["kind"] = "boolean", ["nullable"] = false };
            }
            if (target == typeof(int))
            {
                return new JsonObject
                {
                    ["kind"] = "int32",
                    ["fromString"] = options.NumberHandling.HasFlag(JsonNumberHandling.AllowReadingFromString),
                    ["nullable"] = false,
                };
            }
            if (target == typeof(string))
            {
                return new JsonObject { ["kind"] = "string", ["nullable"] = true };
            }
            if (target == typeof(DateTimeOffset))
            {
                return new JsonObject { ["kind"] = "dateTimeOffset", ["nullable"] = false };
            }
            if (target.IsEnum)
            {
                Assert.StartsWith("EnumConverter", converter.GetType().Name);
                return new JsonObject { ["kind"] = "enum", ["enum"] = Enum(target), ["nullable"] = false };
            }

            JsonTypeInfo info = options.GetTypeInfo(target);
            if (info.Kind == JsonTypeInfoKind.Enumerable)
            {
                Assert.True(target.IsArray
                    || (target.IsGenericType && target.GetGenericTypeDefinition() == typeof(IReadOnlyList<>)),
                    target.ToString());
                Type element = info.ElementType!;
                return new JsonObject
                {
                    ["kind"] = "list",
                    ["element"] = Describe(element, options.GetTypeInfo(element).Converter),
                    ["nullable"] = true,
                };
            }
            if (info.Kind == JsonTypeInfoKind.Object)
            {
                return new JsonObject { ["kind"] = "object", ["object"] = Object(target), ["nullable"] = true };
            }

            throw new InvalidOperationException($"The native interpreter does not model {target}.");
        }

        private string Enum(Type type)
        {
            string name = type.Name;
            if (Enums.ContainsKey(name))
            {
                return name;
            }

            Assert.Equal(typeof(int), System.Enum.GetUnderlyingType(type));
            Assert.Null(type.GetCustomAttribute<FlagsAttribute>());
            var names = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            var members = new JsonArray();
            // Only the options' own enum converter reads these names; a custom
            // converter is ported by hand, with whatever it writes.
            bool written = options.GetTypeInfo(type).Converter.GetType().Assembly
                == typeof(JsonSerializer).Assembly;
            foreach (FieldInfo field in type.GetFields(BindingFlags.Public | BindingFlags.Static))
            {
                Assert.Null(field.GetCustomAttribute<JsonStringEnumMemberNameAttribute>());
                Assert.True(names.Add(field.Name), $"{name}.{field.Name} repeats a name");
                // The name the configured enum converter writes, which a naming policy would change.
                string? serialized = written
                    ? JsonSerializer.SerializeToElement(field.GetValue(null), type, options).GetString()
                    : null;
                members.Add(new JsonArray(field.Name, (int)field.GetValue(null)!, serialized));
            }
            Enums[name] = members;
            return name;
        }
    }
}
