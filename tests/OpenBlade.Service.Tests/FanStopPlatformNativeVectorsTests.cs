using System.ComponentModel;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.FanStop;

namespace OpenBlade.Service.Tests;

// The native Fan Stop platform edge (rust/crates/openblade-platform-windows:
// fan_stop_port and the Hid and Controllers readers of fan_stop_admission) is
// pinned against managed So6120InpOutBytePort, So6120OwnedInpOutHandle, the
// exceptions So6120WindowsSupervisedMetadata's Hid stage raises, and its
// controller names. Port rows run over a scripted ISo6120InpOutNative and a
// handle whose close is scripted: no row opens a device, enumerates HID
// interfaces, or reads processes or services.
public sealed class FanStopPlatformNativeVectorsTests
{
    private const string Vectors = "fan-stop-platform-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_FAN_STOP_PLATFORM_VECTORS";

    private const string Comment =
        "Recorded by FanStopPlatformNativeVectorsTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_FAN_STOP_PLATFORM_VECTORS set to this directory. The selectable row "
        + "records every index So6120InpOutBytePort.SelectIndex passes to the native call. A request row "
        + "records the one native call its operation makes: [control code, input hex, output length or "
        + "null]. A result row runs its operation over a native call that returns native [succeeded, "
        + "bytesReturned, error] and writes value to any output, or over a disposed port, and records the "
        + "So6120PortResult [succeeded, bytesReturned, value, nativeError, effect]. A close row disposes a "
        + "So6120OwnedInpOutHandle whose close returns [succeeded, error] and records its evidence [state, "
        + "nativeError]. An hresult row records the HResult of the exception the Hid stage raises: "
        + "Win32Exception (HidD_GetAttributes, HidD_GetPreparsedData), InvalidOperationException "
        + "(HidP_GetCaps), IOException with a CONFIGRET, or IOException without one. A process row records "
        + "So6120WindowsSupervisedMetadata.IsKnownControllerProcess; a service row "
        + "RazerControllerServiceAliases.MatchesService. A list row records the ordinally sorted values of "
        + "the private name set its member names and whether that set ignores case ordinally.";

    private static readonly string[] Sections =
        ["selectable", "requests", "results", "close", "hresults", "processes", "services", "lists"];

    [Fact]
    public void NativeFanStopPlatformVectors_MatchManagedPort()
    {
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, Vectors)
            : Path.Combine(output, Vectors);
        JsonObject vectors = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
        Assert.Equal(["comment", .. Sections], vectors.Select(member => member.Key).ToArray());
        if (!string.IsNullOrEmpty(output)) { vectors["comment"] = Comment; }
        Assert.Equal(Comment, (string)vectors["comment"]!);
        var failures = new List<string>();
        var names = new HashSet<string>();

        foreach (JsonObject row in Rows("selectable"))
        {
            var native = new ScriptedNative(true, 0, 0, 0);
            using var port = Port(native);
            var indices = new JsonArray();
            for (int index = 0; index <= byte.MaxValue; index++)
            {
                int before = native.Calls.Count;
                _ = port.SelectIndex((byte)index);
                if (native.Calls.Count != before) { indices.Add(index); }
            }
            Record(row, "indices", indices);
        }
        foreach (JsonObject row in Rows("requests"))
        {
            var native = new ScriptedNative(true, 1, 0, 0);
            using var port = Port(native);
            _ = Run(port, row);
            Record(row, "calls", new JsonArray([.. native.Calls.Select(call => (JsonNode)new JsonArray(
                call.Control, Convert.ToHexString(call.Input), call.OutputLength))]));
        }
        foreach (JsonObject row in Rows("results"))
        {
            JsonArray? scripted = row["native"]?.AsArray();
            var native = scripted is null
                ? new ScriptedNative(true, 1, 0, 0)
                : new ScriptedNative((bool)scripted[0]!, (uint)scripted[1]!, (int)scripted[2]!,
                    (byte)(int)(row["value"] ?? 0));
            var port = Port(native);
            if (scripted is null) { port.Dispose(); }
            So6120PortResult result = Run(port, row);
            port.Dispose();
            Record(row, "result", new JsonArray(result.Succeeded, result.BytesReturned, result.Value,
                result.NativeError, (int)result.Effect));
        }
        foreach (JsonObject row in Rows("close"))
        {
            JsonArray close = row["native"]!.AsArray();
            var handle = new So6120OwnedInpOutHandle(1, _ => new((bool)close[0]!, (int)close[1]!));
            So6120NativeCloseEvidence evidence = handle.Evidence;
            handle.Dispose();
            Record(row, "evidence", new JsonArray((int)evidence.State, evidence.NativeError));
        }
        foreach (JsonObject row in Rows("hresults"))
        {
            Exception exception = (string)row["exception"]! switch
            {
                "Win32Exception" => new Win32Exception((int)row["native"]!),
                "InvalidOperationException" => new InvalidOperationException("HidP_GetCaps failed."),
                "IOException" when row["configret"] is JsonNode code =>
                    new IOException("HID interface list size query failed.", (int)code),
                "IOException" => new IOException("Invalid HID interface list size."),
                string other => throw new InvalidDataException(other),
            };
            Record(row, "hresult", exception.HResult);
        }
        foreach (JsonObject row in Rows("processes"))
        {
            Record(row, "known", So6120WindowsSupervisedMetadata.IsKnownControllerProcess((string)row["process"]!));
        }
        foreach (JsonObject row in Rows("services"))
        {
            Record(row, "matches", RazerControllerServiceAliases.MatchesService(
                (string)row["service"]!, (string)row["display"]!));
        }
        foreach (JsonObject row in Rows("lists"))
        {
            string[] member = ((string)row["member"]!).Split('.');
            Type owner = member[0] switch
            {
                nameof(RazerControllerServiceAliases) => typeof(RazerControllerServiceAliases),
                nameof(So6120WindowsSupervisedMetadata) => typeof(So6120WindowsSupervisedMetadata),
                string other => throw new InvalidDataException(other),
            };
            var set = (HashSet<string>)owner.GetField(member[1], BindingFlags.NonPublic | BindingFlags.Static)!
                .GetValue(null)!;
            Record(row, "values", new JsonArray([.. set.Order(StringComparer.Ordinal).Select(value => (JsonNode)value)]));
            Record(row, "ignoresCase", ReferenceEquals(set.Comparer, StringComparer.OrdinalIgnoreCase));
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

        IEnumerable<JsonObject> Rows(string section)
        {
            foreach (JsonNode? entry in vectors[section]!.AsArray())
            {
                JsonObject row = entry!.AsObject();
                Assert.True(names.Add((string)row["name"]!), (string?)row["name"]);
                yield return row;
            }
        }

        void Record(JsonObject row, string member, JsonNode? observed)
        {
            if (!string.IsNullOrEmpty(output)) { row[member] = observed; }
            else if (!JsonNode.DeepEquals(row[member], observed))
            {
                failures.Add($"{row["name"]} {member}: {observed?.ToJsonString() ?? "null"}");
            }
        }
    }

    private static So6120InpOutBytePort Port(ScriptedNative native) =>
        new(new So6120OwnedInpOutHandle(1, _ => new(true, 0)), native);

    private static So6120PortResult Run(So6120InpOutBytePort port, JsonObject row) =>
        (string)row["operation"]! switch
        {
            "select" => port.SelectIndex((byte)(int)row["argument"]!),
            "read" => port.ReadData(),
            "write" => port.WriteData((byte)(int)row["argument"]!),
            string other => throw new InvalidDataException(other),
        };

    private sealed record Call(uint Control, byte[] Input, int? OutputLength);

    private sealed class ScriptedNative(bool succeeded, uint returned, int error, byte value) : ISo6120InpOutNative
    {
        public List<Call> Calls { get; } = [];

        public So6120InpOutNativeResult Invoke(SafeHandle handle, uint controlCode, byte[] input, byte[]? output)
        {
            Calls.Add(new(controlCode, [.. input], output?.Length));
            if (output is not null) { Array.Fill(output, value); }
            return new(succeeded, returned, error);
        }
    }
}
