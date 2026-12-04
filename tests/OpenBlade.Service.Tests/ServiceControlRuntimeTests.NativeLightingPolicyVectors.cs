using System.Buffers.Binary;
using System.Reflection;
using System.Security.Principal;
using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// The native Service's lighting policy slice (L4a,
// tools/openblade-windows-host/src/windows/scm/installed/lighting_policy.rs)
// is pinned against managed. A codec row is one framed request body and
// whether managed's codec accepts it; a reply row is managed's runtime reply
// to one request on exact RZ09-0581 capabilities in one scenario; a status
// row is the lighting policy members managed publishes in each view; an
// ownership row is the renderer ownership managed's production port names
// for each effect. The Rust tests replay every section and assert each
// documented deviation literally.
public sealed partial class ServiceControlRuntimeTests
{
    private const string NativeLightingPolicyVectors = "lighting-policy-vectors.json";
    private const string RegenerateNativeLightingPolicyVectors =
        "OPENBLADE_REGENERATE_NATIVE_LIGHTING_POLICY_VECTORS";

    private const string NativeLightingPolicyComment =
        "Recorded by ServiceControlRuntimeTests.NativeLightingPolicyVectors; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_LIGHTING_POLICY_VECTORS set to this directory. A codec row "
        + "holds a request body and whether IpcMessageCodec.ReadRequestAsync accepts it. A reply row "
        + "runs one request on the exact RZ09-0581 battery and production lighting capabilities, "
        + "with RZ09-0581 firmware and the active user activated: verified observes the device, "
        + "standby then enters the low-power gate, and unverified has no device. It records the "
        + "status (ControlOperationStatus as a number), the message, the lighting writes and the "
        + "saved control mode after it. A status row holds the lighting policy members of each "
        + "scenario's status in the active view and in ControlRequestHandler's inactive-session and "
        + "non-interactive projections. An ownership row is ProductionLightingPort.OwnershipFor of "
        + "each effect.";

    private static readonly string[] NativeLightingPolicySections =
        ["codec", "replies", "status", "ownership"];

    [Fact]
    public async Task NativeLightingPolicyVectors_MatchManagedCodecAndRuntime()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeLightingPolicyVectors);
        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, NativeLightingPolicyVectors)
            : Path.Combine(output, NativeLightingPolicyVectors);
        var sections = new JsonObject
        {
            ["codec"] = await LightingPolicyCodecRowsAsync(),
            ["replies"] = new JsonArray(),
            ["status"] = new JsonArray(),
            ["ownership"] = LightingOwnershipRows(),
        };
        foreach (string scenario in new[] { "verified", "standby", "unverified" })
        {
            (JsonArray replies, JsonObject status) = await LightingPolicyScenarioAsync(scenario);
            foreach (JsonNode? reply in replies)
            {
                sections["replies"]!.AsArray().Add(reply!.DeepClone());
            }

            sections["status"]!.AsArray().Add(status);
        }

        if (!string.IsNullOrEmpty(output))
        {
            // One row per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":")
                .Append(JsonValue.Create(NativeLightingPolicyComment).ToJsonString());
            foreach (string section in NativeLightingPolicySections)
            {
                text.Append(",\n\"").Append(section).Append("\":[\n")
                    .AppendJoin(",\n", sections[section]!.AsArray().Select(row => row!.ToJsonString()))
                    .Append("\n]");
            }

            text.Append("\n}\n");
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }

        JsonObject recorded = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
        Assert.Equal(["comment", .. NativeLightingPolicySections], recorded.Select(member => member.Key));
        Assert.Equal(NativeLightingPolicyComment, recorded["comment"]!.GetValue<string>());
        foreach (string section in NativeLightingPolicySections)
        {
            Assert.True(JsonNode.DeepEquals(recorded[section], sections[section]),
                $"{section}: {sections[section]!.ToJsonString()}");
        }
    }

    // Each body is the operation's members after the header. Quoted numbers
    // and a member name in another case are rows the native codec refuses by
    // design; the Rust replay names them.
    private static async Task<JsonArray> LightingPolicyCodecRowsAsync()
    {
        string black = Convert.ToBase64String(new byte[AmbientLightingFrame.RgbByteCount]);
        byte[] lit = new byte[AmbientLightingFrame.RgbByteCount];
        lit[3] = 1;
        byte[] hole = new byte[AmbientLightingFrame.RgbByteCount];
        hole[0] = 1;
        (string Name, string Operation, string Body)[] rows =
        [
            ("policy/enabled", "setExternalLightingOverridePolicy", "\"enabled\":true"),
            ("policy/missing", "setExternalLightingOverridePolicy", ""),
            ("independent/brightness", "setIndependentLightingOverride",
                "\"value\":{\"value\":{\"brightness\":50},\"lifetime\":1}"),
            ("independent/every-member", "setIndependentLightingOverride",
                "\"value\":{\"value\":{\"brightness\":100,\"logoMode\":2,\"vaporChamberLightingEnabled\":true,"
                + "\"touchpadStatusIndicatorEnabled\":false},\"lifetime\":0}"),
            ("independent/cleared", "setIndependentLightingOverride", "\"value\":null"),
            ("independent/missing", "setIndependentLightingOverride", ""),
            ("independent/empty", "setIndependentLightingOverride", "\"value\":{\"value\":{},\"lifetime\":1}"),
            ("independent/brightness-101", "setIndependentLightingOverride",
                "\"value\":{\"value\":{\"brightness\":101},\"lifetime\":1}"),
            ("independent/logo-3", "setIndependentLightingOverride",
                "\"value\":{\"value\":{\"logoMode\":3},\"lifetime\":1}"),
            ("independent/lifetime-2", "setIndependentLightingOverride",
                "\"value\":{\"value\":{\"brightness\":1},\"lifetime\":2}"),
            ("independent/no-lifetime", "setIndependentLightingOverride",
                "\"value\":{\"value\":{\"brightness\":1}}"),
            ("independent/null-settings", "setIndependentLightingOverride",
                "\"value\":{\"value\":null,\"lifetime\":1}"),
            ("independent/unknown-member", "setIndependentLightingOverride",
                "\"value\":{\"value\":{\"brightness\":1,\"glow\":1},\"lifetime\":1}"),
            ("mode/openBlade", "setKeyboardLightingControlMode", "\"mode\":0"),
            ("mode/windowsDynamicLighting", "setKeyboardLightingControlMode", "\"mode\":1"),
            ("mode/undefined", "setKeyboardLightingControlMode", "\"mode\":2"),
            ("mode/negative", "setKeyboardLightingControlMode", "\"mode\":-1"),
            ("mode/missing", "setKeyboardLightingControlMode", ""),
            ("mode/quoted", "setKeyboardLightingControlMode", "\"mode\":\"0\""),
            ("mode/pascal-case", "setKeyboardLightingControlMode", "\"Mode\":0"),
            ("suppression/display-off", "setLightingSuppression", "\"reason\":0,\"suppressed\":true"),
            ("suppression/user-idle", "setLightingSuppression", "\"reason\":1,\"suppressed\":false"),
            ("suppression/undefined", "setLightingSuppression", "\"reason\":2,\"suppressed\":true"),
            ("pulse/slot", "pulseReactiveKey", "\"pulse\":{\"matrixSlot\":5}"),
            ("pulse/timestamp", "pulseReactiveKey", "\"pulse\":{\"matrixSlot\":113,\"observedTimestamp\":7}"),
            ("pulse/null-timestamp", "pulseReactiveKey",
                "\"pulse\":{\"matrixSlot\":0,\"observedTimestamp\":null}"),
            ("pulse/slot-114", "pulseReactiveKey", "\"pulse\":{\"matrixSlot\":114}"),
            ("pulse/no-slot", "pulseReactiveKey", "\"pulse\":{}"),
            ("pulse/null", "pulseReactiveKey", "\"pulse\":null"),
            ("ambient/black", "pushAmbientLightingFrame", $"\"rgbBytes\":\"{black}\""),
            ("ambient/lit-slot", "pushAmbientLightingFrame",
                $"\"rgbBytes\":\"{Convert.ToBase64String(lit)}\""),
            ("ambient/lit-hole", "pushAmbientLightingFrame",
                $"\"rgbBytes\":\"{Convert.ToBase64String(hole)}\""),
            ("ambient/short", "pushAmbientLightingFrame",
                $"\"rgbBytes\":\"{Convert.ToBase64String(new byte[AmbientLightingFrame.RgbByteCount - 3])}\""),
            ("ambient/null", "pushAmbientLightingFrame", "\"rgbBytes\":null"),
            ("uniform/color", "pushUniformLightingFrame",
                "\"frame\":{\"color\":{\"red\":1,\"green\":2,\"blue\":3}}"),
            ("uniform/null", "pushUniformLightingFrame", "\"frame\":null"),
            ("uniform/no-blue", "pushUniformLightingFrame", "\"frame\":{\"color\":{\"red\":1,\"green\":2}}"),
            ("uniform/empty-color", "pushUniformLightingFrame", "\"frame\":{\"color\":{}}"),
            ("uniform/null-color", "pushUniformLightingFrame", "\"frame\":{\"color\":null}"),
            ("uniform/no-color", "pushUniformLightingFrame", "\"frame\":{}"),
            ("uniform/color-array", "pushUniformLightingFrame", "\"frame\":{\"color\":[1,2,3]}"),
            ("uniform/red-256", "pushUniformLightingFrame",
                "\"frame\":{\"color\":{\"red\":256,\"green\":2,\"blue\":3}}"),
            ("uniform/quoted-red", "pushUniformLightingFrame",
                "\"frame\":{\"color\":{\"red\":\"1\",\"green\":2,\"blue\":3}}"),
            ("mute/muted", "setPlaybackMuteIndicator", "\"muted\":true"),
            ("advisory/may-control", "reportWindowsDynamicLightingAdvisory",
                "\"modelNumber\":\"RZ09-0528\",\"advisory\":2"),
            ("advisory/off", "reportWindowsDynamicLightingAdvisory",
                "\"modelNumber\":\"RZ09-0530\",\"advisory\":1"),
            ("advisory/unknown", "reportWindowsDynamicLightingAdvisory",
                "\"modelNumber\":\"RZ09-0528\",\"advisory\":0"),
            ("advisory/undefined", "reportWindowsDynamicLightingAdvisory",
                "\"modelNumber\":\"RZ09-0528\",\"advisory\":3"),
            ("advisory/unlisted", "reportWindowsDynamicLightingAdvisory",
                "\"modelNumber\":\"RZ09-0581\",\"advisory\":2"),
            ("advisory/lowercase", "reportWindowsDynamicLightingAdvisory",
                "\"modelNumber\":\"rz09-0528\",\"advisory\":2"),
        ];
        var codec = new JsonArray();
        foreach ((string name, string operation, string body) in rows)
        {
            string request = $"{{\"operation\":\"{operation}\",\"version\":{OpenBladeIpc.ProtocolVersion},"
                + "\"requestId\":\"aaaaaaaa-bbbb-cccc-dddd-000000000001\""
                + (body.Length == 0 ? "" : "," + body) + "}";
            codec.Add(new JsonObject
            {
                ["name"] = name,
                ["request"] = request,
                ["accepted"] = await LightingPolicyCodecAcceptsAsync(request),
            });
        }

        return codec;
    }

    private static async Task<bool> LightingPolicyCodecAcceptsAsync(string request)
    {
        byte[] payload = Encoding.UTF8.GetBytes(request);
        using var frame = new MemoryStream();
        byte[] prefix = new byte[sizeof(int)];
        BinaryPrimitives.WriteInt32LittleEndian(prefix, payload.Length);
        frame.Write(prefix);
        frame.Write(payload);
        frame.Position = 0;
        try
        {
            _ = await IpcMessageCodec.ReadRequestAsync(frame, default);
            return true;
        }
        catch (InvalidDataException)
        {
            return false;
        }
    }

    private static JsonArray LightingOwnershipRows()
    {
        MethodInfo ownershipFor = typeof(ProductionLightingFactory).Assembly
            .GetType("OpenBlade.Protocol.ProductionLightingPort", throwOnError: true)!
            .GetMethod("OwnershipFor", BindingFlags.NonPublic | BindingFlags.Static)!;
        var rows = new JsonArray();
        foreach (LightingEffect effect in Enum.GetValues<LightingEffect>())
        {
            var ownership = (LightingRendererOwnershipState)ownershipFor.Invoke(null, [effect])!;
            rows.Add(new JsonObject { ["effect"] = effect.ToString(), ["ownership"] = (int)ownership });
        }

        return rows;
    }

    private async Task<(JsonArray Replies, JsonObject Status)> LightingPolicyScenarioAsync(string scenario)
    {
        DeviceCapabilities capabilities = NativeProfileDeviceCapabilities(out ProfileSetValidator validator);
        string directory = Path.Combine(Path.GetTempPath(), "openblade-lighting-policy-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(directory);
        try
        {
            TestContext context = CreateContext(
                providerAvailable: scenario != "unverified",
                firmwareVersions: new FirmwareVersions("1.00", "1.00", "1.0.0.0", "Unavailable", "RZ09-0581"),
                profileValidator: validator,
                userConfigurationRepository: new RecordingUserConfigurationRepository(
                    new Dictionary<string, ProfileSet>
                    {
                        [AdvisoryUser.Value] = ProfileDefaults.CreateSafeDefaults(),
                        [OtherAdvisoryUser.Value] = ProfileDefaults.CreateSafeDefaults(),
                    },
                    directory));
            using ServiceControlRuntime runtime = context.Runtime;
            context.Device.Capabilities = capabilities;
            await runtime.ObserveAsync(CancellationToken.None);
            await runtime.ActivateUserAsync(AdvisoryUser, static () => true, CancellationToken.None);
            await runtime.ObserveAsync(CancellationToken.None);
            if (scenario == "standby")
            {
                Assert.True(context.LowPowerGate.Enter());
            }

            (string Name, Func<Task<ControlOperationResult>> Run)[] requests =
            [
                ("independent/brightness", () => runtime.SetIndependentLightingOverrideAsync(
                    new(new IndependentLightingSettings(Brightness: 50), OverrideLifetime.Persistent),
                    CancellationToken.None)),
                ("independent/cleared", () => runtime.SetIndependentLightingOverrideAsync(
                    null, CancellationToken.None)),
                ("uniform/color", () => runtime.PushUniformLightingFrameAsync(
                    new UniformLightingFrame(new RgbColor(1, 2, 3)), CancellationToken.None)),
                ("mode/windowsDynamicLighting", () => runtime.SetKeyboardLightingControlModeAsync(
                    KeyboardLightingControlMode.WindowsDynamicLighting, CancellationToken.None)),
                ("mode/openBlade", () => runtime.SetKeyboardLightingControlModeAsync(
                    KeyboardLightingControlMode.OpenBlade, CancellationToken.None)),
                ("advisory/active", () => ReportAdvisoryAsync(
                    context, "RZ09-0528", WindowsDynamicLightingAdvisory.MayControl)),
                ("advisory/lost-session", () => ReportAdvisoryAsync(
                    context, "RZ09-0528", WindowsDynamicLightingAdvisory.MayControl,
                    stillControlsSession: static () => false)),
                ("advisory/other-user", () => ReportAdvisoryAsync(
                    context, "RZ09-0528", WindowsDynamicLightingAdvisory.MayControl, OtherAdvisoryUser)),
            ];
            var replies = new JsonArray();
            foreach ((string name, Func<Task<ControlOperationResult>> run) in requests)
            {
                int writes = context.Device.LightingSetCalls;
                ControlOperationResult result = await run();
                replies.Add(new JsonObject
                {
                    ["scenario"] = scenario,
                    ["request"] = name,
                    ["status"] = (int)result.Status,
                    ["message"] = result.Message,
                    ["lightingWrites"] = context.Device.LightingSetCalls - writes,
                    ["mode"] = (int)runtime.GetStatus().KeyboardLightingControlMode,
                });
            }

            ServiceStatusSnapshot active = runtime.GetStatus();
            return (replies, new JsonObject
            {
                ["scenario"] = scenario,
                ["active"] = LightingPolicyMembers(active),
                ["inactiveSession"] = LightingPolicyMembers(
                    ProjectForAccess(active, SessionControlAccess.InactiveSession)),
                ["notInteractive"] = LightingPolicyMembers(
                    ProjectForAccess(active, SessionControlAccess.NotInteractive)),
            });
        }
        finally
        {
            Directory.Delete(directory, recursive: true);
        }
    }

    private static ServiceStatusSnapshot ProjectForAccess(
        ServiceStatusSnapshot snapshot, SessionControlAccess access) =>
        (ServiceStatusSnapshot)typeof(ControlRequestHandler)
            .GetMethod("ProjectStatus", BindingFlags.NonPublic | BindingFlags.Static,
                [typeof(ServiceStatusSnapshot), typeof(SessionControlAccess)])!
            .Invoke(null, [snapshot, access])!;

    private static JsonObject LightingPolicyMembers(ServiceStatusSnapshot status) => new()
    {
        ["lightingRendererOwnership"] = (int)status.LightingRendererOwnership,
        ["lightingSuppressions"] = status.LightingSuppressions is { } suppressions
            ? new JsonArray(suppressions.Select(reason => (JsonNode?)JsonValue.Create((int)reason)).ToArray())
            : null,
        ["keyboardLightingControlMode"] = (int)status.KeyboardLightingControlMode,
        ["alwaysOverrideExternalLightingChanges"] = status.AlwaysOverrideExternalLightingChanges,
        ["lightingRefreshRate"] = (int)status.LightingRefreshRate,
    };
}
