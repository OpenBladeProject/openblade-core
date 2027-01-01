using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// Managed's refusal of a temporary full charge change while the shared Power Mode
// Control byte has another setting on, for every byte with one. The protocol crate
// (rust/crates/openblade-protocol/src/battery/tests.rs) replays the text and the native
// Service (readiness_tests/temporary_charge_blockers.rs) the replies.
public sealed partial class ServiceControlRuntimeTests
{
    private const string NativeTemporaryFullChargeVectors = "temporary-full-charge-refusal-vectors.json";
    private const string RegenerateNativeTemporaryFullChargeVectors =
        "OPENBLADE_REGENERATE_NATIVE_TEMPORARY_FULL_CHARGE_VECTORS";

    private const string NativeTemporaryFullChargeComment =
        "Recorded by ServiceControlRuntimeTests.NativeTemporaryFullChargeVectors; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_TEMPORARY_FULL_CHARGE_VECTORS set to this directory. rows is every defined "
        + "07/8F byte with a bit other than temporary full charge (0x04). refusal is "
        + "TemporaryFullChargeProtocol.OtherSettingsBlockMessage. status and message are what "
        + "ServiceControlRuntime.SetFullChargeOverrideAsync(enabled) replies when the device refuses with it, "
        + "for the one change that byte leaves to make. unplugged is the status message after the automatic "
        + "cancel on battery power meets the same refusal, null when no charge is on.";

    [Fact]
    public async Task NativeTemporaryFullChargeVectors_MatchManaged()
    {
        var rows = new JsonArray();
        for (int flags = 0; flags <= byte.MaxValue; flags++)
        {
            if (TemporaryFullChargeProtocol.TryDecodeQuery([(byte)flags], out bool active, out byte otherSettings)
                && otherSettings != 0)
            {
                rows.Add(await NativeTemporaryFullChargeRefusalAsync(flags, active, otherSettings));
            }
        }

        var expected = new JsonObject { ["comment"] = NativeTemporaryFullChargeComment, ["rows"] = rows };
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeTemporaryFullChargeVectors);
        if (!string.IsNullOrEmpty(output))
        {
            // One row per line keeps the shared file reviewable in a diff.
            string text = new StringBuilder("{\n\"comment\":").Append(expected["comment"]!.ToJsonString())
                .Append(",\n\"rows\":[\n").AppendJoin(",\n", rows.Select(row => row!.ToJsonString()))
                .Append("\n]\n}\n").ToString();
            File.WriteAllText(Path.Combine(output, NativeTemporaryFullChargeVectors), text,
                new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }

        JsonNode recorded = JsonNode.Parse(
            File.ReadAllText(Path.Combine(AppContext.BaseDirectory, NativeTemporaryFullChargeVectors)))!;
        Assert.True(JsonNode.DeepEquals(recorded, expected), expected.ToJsonString());
    }

    private async Task<JsonNode> NativeTemporaryFullChargeRefusalAsync(int flags, bool active, byte otherSettings)
    {
        string refusal = TemporaryFullChargeProtocol.OtherSettingsBlockMessage(otherSettings);
        TestContext context = await NativeTemporaryFullChargeContextAsync(active, refusal);
        using ServiceControlRuntime runtime = context.Runtime;
        ControlOperationResult result = await runtime.SetFullChargeOverrideAsync(!active, CancellationToken.None);
        Assert.Equal(["SetTemporaryFullCharge"], context.Device.BatterySetterCalls);

        string? unplugged = null;
        if (active)
        {
            TestContext battery = await NativeTemporaryFullChargeContextAsync(active, refusal);
            using ServiceControlRuntime batteryRuntime = battery.Runtime;
            battery.Telemetry.Current = CreateTelemetry(PowerSource.Battery);
            await batteryRuntime.HandlePowerSourceChangedAsync(CancellationToken.None);
            Assert.Equal(["SetTemporaryFullCharge"], battery.Device.BatterySetterCalls);
            unplugged = batteryRuntime.GetStatus().Message;
        }

        return new JsonObject
        {
            ["flags"] = flags,
            ["refusal"] = refusal,
            ["enabled"] = !active,
            ["status"] = (int)result.Status,
            ["message"] = result.Message,
            ["unplugged"] = unplugged,
        };
    }

    private async Task<TestContext> NativeTemporaryFullChargeContextAsync(bool active, string refusal)
    {
        TestContext context = CreateWritableContext();
        context.Device.ConfirmedState = context.Device.ConfirmedState with
        {
            Battery = new ConfirmedBatteryState(protectionEnabled: true, chargeLimitPercent: 80, temporaryFullCharge: active),
        };
        await context.Runtime.ObserveAsync(CancellationToken.None);
        context.Device.TemporaryFullChargeFailure = new BladeWriteException(
            WriteSubmissionState.KnownNotApplied, refusal);
        return context;
    }
}
