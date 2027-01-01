using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;

namespace OpenBlade.Service.Tests;

// The native Service's Windows Dynamic Lighting advisory
// (tools/openblade-windows-host/src/windows/scm/installed/lighting_advisory.rs)
// is pinned against managed: what the real runtime replies and publishes
// while reports, user switches, lost sessions and lost devices follow each
// other, and that none of it writes lighting. The Rust test replays the file.
public sealed partial class ServiceControlRuntimeTests
{
    private const string NativeDynamicLightingVectors = "dynamic-lighting-service-vectors.json";
    private const string RegenerateNativeDynamicLightingVectors =
        "OPENBLADE_REGENERATE_NATIVE_DYNAMIC_LIGHTING_SERVICE_VECTORS";
    private static readonly JsonSerializerOptions ReadableDynamicLighting =
        new() { Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };

    private const string NativeDynamicLightingComment =
        "Recorded by ServiceControlRuntimeTests.NativeDynamicLightingVectors; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_DYNAMIC_LIGHTING_SERVICE_VECTORS set to this directory. A scenario "
        + "verifies laptop model for the active user first, who owns a Static renderer. A step reports an "
        + "advisory for a model as user first or other, activates a user, loses or regains the console session "
        + "of the reports or the device and observes until that shows, or only observes. It expects the reply, when there is "
        + "one, the published advisory, and whether the step itself published a status for a report. No step "
        + "writes lighting or changes its owner.";

    private const string NativeDynamicLightingInputs = """
        [
        {"name":"recorded","model":"RZ09-0528","steps":[{"report":{"model":"RZ09-0528","advisory":2,"user":"first"}},{"observe":true},{"report":{"model":"RZ09-0528","advisory":2,"user":"first"}},{"report":{"model":"RZ09-0528","advisory":1,"user":"first"}}]},
        {"name":"every-model/0529","model":"RZ09-0529","steps":[{"report":{"model":"RZ09-0529","advisory":2,"user":"first"}}]},
        {"name":"every-model/0509","model":"RZ09-0509","steps":[{"report":{"model":"RZ09-0509","advisory":2,"user":"first"}}]},
        {"name":"every-model/0510","model":"RZ09-0510","steps":[{"report":{"model":"RZ09-0510","advisory":1,"user":"first"}}]},
        {"name":"every-model/0530","model":"RZ09-0530","steps":[{"report":{"model":"RZ09-0530","advisory":2,"user":"first"}}]},
        {"name":"another-model","model":"RZ09-0529","steps":[{"report":{"model":"RZ09-0529","advisory":2,"user":"first"}},{"report":{"model":"RZ09-0528","advisory":1,"user":"first"}}]},
        {"name":"unlisted-laptop","model":"RZ09-0581","steps":[{"report":{"model":"RZ09-0528","advisory":2,"user":"first"}}]},
        {"name":"another-user","model":"RZ09-0529","steps":[{"report":{"model":"RZ09-0529","advisory":2,"user":"other"}},{"report":{"model":"RZ09-0529","advisory":1,"user":"first"}},{"report":{"model":"RZ09-0529","advisory":2,"user":"other"}}]},
        {"name":"user-switch","model":"RZ09-0529","steps":[{"report":{"model":"RZ09-0529","advisory":2,"user":"first"}},{"activate":"other"},{"activate":"first"},{"report":{"model":"RZ09-0529","advisory":2,"user":"first"}}]},
        {"name":"same-user-again","model":"RZ09-0529","steps":[{"report":{"model":"RZ09-0529","advisory":2,"user":"first"}},{"activate":"first"}]},
        {"name":"lost-session","model":"RZ09-0529","steps":[{"report":{"model":"RZ09-0529","advisory":2,"user":"first"}},{"session":false},{"session":true}]},
        {"name":"lost-device","model":"RZ09-0529","steps":[{"report":{"model":"RZ09-0529","advisory":2,"user":"first"}},{"device":false},{"report":{"model":"RZ09-0529","advisory":1,"user":"first"}},{"device":true}]}
        ]
        """;

    [Fact]
    public async Task NativeDynamicLightingVectors_MatchTheManagedRuntime()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeDynamicLightingVectors);
        bool regenerating = !string.IsNullOrEmpty(output);
        string path = Path.Combine(regenerating ? output! : AppContext.BaseDirectory, NativeDynamicLightingVectors);
        JsonArray scenarios = JsonNode.Parse(NativeDynamicLightingInputs)!.AsArray();
        foreach (JsonNode? scenario in scenarios)
        {
            scenario!["expect"] = await DynamicLightingScenarioAsync(scenario.AsObject());
        }

        if (regenerating)
        {
            // One scenario per line keeps the shared file reviewable in a diff.
            string text = new StringBuilder("{\n\"comment\":")
                .Append(JsonSerializer.Serialize(NativeDynamicLightingComment, ReadableDynamicLighting))
                .Append(",\n\"scenarios\":[\n")
                .AppendJoin(",\n", scenarios.Select(row => row!.ToJsonString(ReadableDynamicLighting)))
                .Append("\n]\n}\n")
                .ToString();
            await File.WriteAllTextAsync(path, text, new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }

        JsonObject recorded = JsonNode.Parse(await File.ReadAllTextAsync(path))!.AsObject();
        Assert.Equal(["comment", "scenarios"], recorded.Select(member => member.Key));
        Assert.Equal(NativeDynamicLightingComment, (string?)recorded["comment"]);
        Assert.True(JsonNode.DeepEquals(recorded["scenarios"], scenarios), scenarios.ToJsonString());
    }

    private async Task<JsonArray> DynamicLightingScenarioAsync(JsonObject scenario)
    {
        // A laptop outside the list needs the advisory context's own checks.
        TestContext context = await CreateLampArrayAdvisoryContextAsync((string)scenario["model"]!);
        int writes = context.Device.LightingSetCalls;
        bool controls = true;
        var results = new JsonArray();
        foreach (JsonNode? step in scenario["steps"]!.AsArray())
        {
            var result = new JsonObject();
            if (step!["report"] is JsonObject report)
            {
                long revision = context.Runtime.GetStatus().Revision;
                ControlOperationResult reply = await ReportAdvisoryAsync(
                    context,
                    (string)report["model"]!,
                    (WindowsDynamicLightingAdvisory)(int)report["advisory"]!,
                    (string)report["user"]! == "first" ? AdvisoryUser : OtherAdvisoryUser,
                    () => controls);
                result["status"] = (int)reply.Status;
                result["message"] = reply.Message;
                result["published"] = context.Runtime.GetStatus().Revision != revision;
            }
            else
            {
                if (step["activate"] is { } user)
                {
                    await context.Runtime.ActivateUserAsync(
                        (string)user! == "first" ? AdvisoryUser : OtherAdvisoryUser,
                        static () => true,
                        CancellationToken.None);
                }

                controls = (bool?)step["session"] ?? controls;
                context.Provider.Available = (bool?)step["device"] ?? context.Provider.Available;
                await context.Runtime.ObserveAsync(CancellationToken.None);
                // One failed observation keeps the verified laptop.
                for (int retry = 0; retry < 10 && !context.Provider.Available && context.Runtime.GetStatus().DeviceVerified; retry++)
                {
                    await context.Runtime.ObserveAsync(CancellationToken.None);
                }

                Assert.Equal(context.Provider.Available, context.Runtime.GetStatus().DeviceVerified);
            }

            result["advisory"] = (int)context.Runtime.GetStatus().WindowsDynamicLightingAdvisory;
            results.Add(result);
            if (step["report"] is not null)
            {
                Assert.Equal(writes, context.Device.LightingSetCalls);
            }

            writes = context.Device.LightingSetCalls;
        }

        return results;
    }
}
