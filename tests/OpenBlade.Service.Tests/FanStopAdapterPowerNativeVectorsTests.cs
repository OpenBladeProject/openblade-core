using System.Text;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// The guardian's native 07/8C query (rust/crates/openblade-protocol/src/adapter_power.rs
// and tools/openblade-windows-host/src/fan_stop_host/adapter_power.rs) is pinned against
// managed AdapterPowerProtocol: the encoded query for transaction 1, every
// AdapterPowerState wire value, Synapse's classified set and TryDecodeQuery's
// state for each pair of levels. Level 0x14 stands for every code
// GetWatts does not name, and 0x10 is Synapse's deliberate gap.
public sealed class FanStopAdapterPowerNativeVectorsTests
{
    private const string Vectors = "fan-stop-adapter-power-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_FAN_STOP_ADAPTER_POWER_VECTORS";

    private static readonly byte[] Levels =
        [.. Enumerable.Range(0x00, 0x15).Select(level => (byte)level), 0x7F, 0xFF];

    [Fact]
    public void NativeAdapterPowerVectors_MatchManagedProtocol()
    {
        string expected = Generate();
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        if (!string.IsNullOrEmpty(output))
        {
            File.WriteAllText(Path.Combine(output, Vectors), expected, new UTF8Encoding(false));
        }

        Assert.Equal(expected, File.ReadAllText(Path.Combine(AppContext.BaseDirectory, Vectors)));
    }

    private static string Generate()
    {
        var text = new StringBuilder("{\n\"comment\":\"Recorded by FanStopAdapterPowerNativeVectorsTests; ")
            .Append("regenerate with ").Append(Regenerate).Append(" set to this directory. ")
            .Append("decoded[actual][recommended] is TryDecodeQuery's state for those level indices.\",\n");
        text.Append("\"query\":\"")
            .Append(Convert.ToHexString(AdapterPowerProtocol.CreateQuery(1).Encode()))
            .Append("\",\n");
        text.Append("\"states\":{")
            .AppendJoin(",", Enum.GetValues<AdapterPowerState>().Select(state => $"\"{state}\":{(int)state}"))
            .Append("},\n");
        text.Append("\"synapse\":[")
            .AppendJoin(",", AdapterPowerProtocol.SynapseAdapterStates.Select(state => (int)state).Order())
            .Append("],\n");
        text.Append("\"levels\":[").AppendJoin(",", Levels.Select(level => (int)level)).Append("],\n");
        text.Append("\"decoded\":[\n")
            .AppendJoin(",\n", Levels.Select(actual => "[" + string.Join(",", Levels.Select(recommended =>
            {
                Assert.True(AdapterPowerProtocol.TryDecodeQuery([actual, recommended], out AdapterPowerState state));
                return ((int)state).ToString(System.Globalization.CultureInfo.InvariantCulture);
            })) + "]"))
            .Append("\n]\n}\n");
        return text.ToString();
    }
}
