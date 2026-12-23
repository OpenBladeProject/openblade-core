using System.Reflection;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// The shared Rust core's exact RZ09-0528 capabilities and profile rules, recorded
// from the production RZ09-0528 factories. The native Service does not serve this
// model; the Rust tests in rust/crates/openblade-domain read the same file.
public sealed partial class ServiceControlRuntimeTests
{
    private const string NativeRz090528ProfileCapabilities = "profile-capabilities-rz09-0528.json";

    private const string NativeRz090528ProfileComment =
        "Recorded by ServiceControlRuntimeTests.NativeRz090528ProfileVectors; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_PROFILE_VECTORS set to this directory. record is the record "
        + "WindowsVerifiedBladeDeviceProvider.ReadCapabilitiesAsync returns over ports that carry "
        + "CreateWindowsRz090528ProductionBattery (with a power reading, as the Service composes it) and "
        + "CreateWindowsRz090528ProductionLighting's capabilities, written by the v94 status codec with each set in numeric order; no driver "
        + "answered about GPU clock offsets, so the model's own policy stands. profile projects the "
        + "members profile validation reads. differences lists the profile-set-vectors-v29.json cases "
        + "this model answers differently from RZ09-0581; every other case there is answered alike. "
        + "cases are this model's own, over the same base.";

    [Fact]
    public async Task NativeRz090528ProfileVectors_MatchTheProductionRz090528Factories()
    {
        // The Service composes the factory with its Windows power reading, without
        // which managed refuses ordinary thermal control on an unclassified source.
        IProductionBatteryPortFactory battery = BatteryValidationFactory.CreateWindowsRz090528ProductionBattery(
            compatibilityPolicy: null,
            capturePowerSource: static () => PowerSource.PluggedIn);
        IProductionLightingPortFactory lighting = BatteryValidationFactory.CreateWindowsRz090528ProductionLighting();
        ProfileSetValidator validator = ServiceComposition.CreateProfileSetValidator(battery, lighting);
        DeviceCapabilities capabilities = await ReadProviderCapabilitiesAsync(
            battery.Capabilities,
            lighting.Capabilities);
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeProfileVectors);
        bool regenerate = !string.IsNullOrEmpty(output);
        string dataDirectory = regenerate ? output! : AppContext.BaseDirectory;
        string path = Path.Combine(dataDirectory, NativeRz090528ProfileCapabilities);
        JsonObject recorded = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
        JsonArray shared = JsonNode.Parse(File.ReadAllText(Path.Combine(dataDirectory, NativeProfileVectors)))!
            ["cases"]!.AsArray();
        JsonNode defaults = await SerializeNativeProfileRequestAsync(ProfileDefaults.CreateSafeDefaults());

        var differences = new JsonArray();
        foreach (JsonNode? entry in shared)
        {
            JsonObject observed = await ObserveNativeProfileVectorAsync(
                defaults, entry!.AsObject(), capabilities, validator);
            if (!JsonNode.DeepEquals(entry["expect"], observed))
            {
                differences.Add(new JsonObject
                {
                    ["name"] = entry["name"]!.DeepClone(),
                    ["expect"] = observed,
                });
            }
        }

        var cases = new JsonArray();
        foreach (JsonNode? entry in recorded["cases"]!.AsArray())
        {
            JsonObject vector = entry!.DeepClone().AsObject();
            vector["expect"] = await ObserveNativeProfileVectorAsync(
                defaults, vector, capabilities, validator);
            cases.Add(vector);
        }

        JsonNode record = (await EncodedStatusAsync(
            CreateContext(providerAvailable: true).Runtime.GetStatus() with
            {
                Capabilities = capabilities,
                ConfirmedState = null,
            }))["capabilities"]!.DeepClone();
        SortRecordedSets(record);
        var current = new JsonObject
        {
            ["comment"] = NativeRz090528ProfileComment,
            ["profile"] = ProjectNativeProfileCapabilities(capabilities),
            ["record"] = record,
            ["differences"] = differences,
            ["cases"] = cases,
        };
        if (regenerate)
        {
            WriteNativeRz090528ProfileVector(path, current);
            return;
        }

        foreach ((string name, JsonNode? value) in current)
        {
            Assert.True(JsonNode.DeepEquals(recorded[name], value), $"{name}: {value!.ToJsonString()}");
        }
        Assert.Equal(current.Count, recorded.Count);
    }

    // Managed's own merge of the two halves, over ports that carry nothing but
    // the recorded capabilities. Neither port can reach a device.
    private static async Task<DeviceCapabilities> ReadProviderCapabilitiesAsync(
        DeviceCapabilities battery,
        DeviceCapabilities lighting)
    {
        using var provider = new WindowsVerifiedBladeDeviceProvider(
            () => VerifiedBladeProviderFixture.Probe(BatteryValidationProbeClassification.Ready),
            CapabilityOnlyFactory<IProductionBatteryPortFactory, IProductionBatteryPort>(battery),
            VerifiedBladeProviderFixture.UnavailableFanRpmFactory(),
            CapabilityOnlyFactory<IProductionLightingPortFactory, IProductionLightingPort>(lighting));
        Assert.True(provider.TryGetVerifiedDevice(out IBladeDevice device));
        return await device.ReadCapabilitiesAsync(CancellationToken.None);
    }

    private static TFactory CapabilityOnlyFactory<TFactory, TPort>(DeviceCapabilities capabilities)
        where TFactory : class
        where TPort : class
    {
        TPort port = CapabilityOnlyProxy.Create<TPort>(capabilities);
        return CapabilityOnlyProxy.Create<TFactory>(
            capabilities,
            Task.FromResult(new HidSessionResult<TPort>(port, null)));
    }

    // Answers Capabilities and OpenAsync, and completes a call that only waits.
    // Any other result would invent a device answer, so it throws.
    public class CapabilityOnlyProxy : DispatchProxy
    {
        private DeviceCapabilities? capabilities;
        private object? opened;

        internal static T Create<T>(DeviceCapabilities capabilities, object? opened = null)
            where T : class
        {
            T proxy = Create<T, CapabilityOnlyProxy>();
            var state = (CapabilityOnlyProxy)(object)proxy;
            state.capabilities = capabilities;
            state.opened = opened;
            return proxy;
        }

        protected override object? Invoke(MethodInfo? targetMethod, object?[]? args) => targetMethod switch
        {
            { Name: "get_Capabilities" } => capabilities,
            { Name: "OpenAsync" } => opened,
            { ReturnType: Type type } when type == typeof(void) => null,
            { ReturnType: Type type } when type == typeof(Task) => Task.CompletedTask,
            { ReturnType: Type type } when type == typeof(ValueTask) => ValueTask.CompletedTask,
            _ => throw new NotSupportedException(targetMethod?.Name),
        };
    }

    // The codec writes a set in enumeration order, which carries no meaning.
    private static void SortRecordedSets(JsonNode record)
    {
        foreach ((string name, JsonNode? value) in record.AsObject().ToArray())
        {
            if (value is JsonArray { Count: > 1 } values
                && values.All(item => item?.GetValueKind() == JsonValueKind.Number))
            {
                record[name] = new JsonArray([.. values
                    .Select(item => item!.GetValue<int>())
                    .Order()
                    .Select(item => (JsonNode)item)]);
            }
        }

        JsonNode custom = record["customPerformance"]!;
        custom["allowedCombinations"] = new JsonArray([.. custom["allowedCombinations"]!.AsArray()
            .OrderBy(pair => (int)pair!["cpu"]!)
            .ThenBy(pair => (int)pair!["gpu"]!)
            .Select(pair => pair!.DeepClone())]);
    }

    // One member of a record and one case per line keep the file reviewable.
    private static void WriteNativeRz090528ProfileVector(string path, JsonObject vector)
    {
        static string Members(JsonNode value) => new StringBuilder("{\n")
            .AppendJoin(",\n", value.AsObject().Select(member =>
                $"{JsonSerializer.Serialize(member.Key)}:{member.Value?.ToJsonString() ?? "null"}"))
            .Append("\n}")
            .ToString();
        static string Items(JsonNode value) => new StringBuilder("[\n")
            .AppendJoin(",\n", value.AsArray().Select(item => item!.ToJsonString()))
            .Append("\n]")
            .ToString();

        string text = $"{{\n\"comment\":{vector["comment"]!.ToJsonString()},\n"
            + $"\"profile\":{Members(vector["profile"]!)},\n"
            + $"\"record\":{Members(vector["record"]!)},\n"
            + $"\"differences\":{Items(vector["differences"]!)},\n"
            + $"\"cases\":{Items(vector["cases"]!)}\n}}\n";
        File.WriteAllText(path, text, new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
    }
}
