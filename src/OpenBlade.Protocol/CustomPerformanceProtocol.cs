using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

internal enum CustomPerformanceDomain : byte
{
    Cpu = 0x01,
    Gpu = 0x02,
}

internal static class CustomPerformanceProtocol
{
    internal const byte CommandClass = 0x0D;
    internal const byte SetCommandId = 0x07;
    internal const byte QueryCommandId = 0x87;
    private const byte PerformanceClass = 0x01;

    /// <summary>
    /// CPU level 4 is Synapse's CPU overclocking level, not a level OpenBlade offers. Every
    /// Synapse module reviewed for Custom stores it while its overclocking option is on
    /// (711 mw/6737 byte 1890647). When the stored CPU level already equals the requested one,
    /// its level setter also writes 4 first (byte 1977324). Synapse replaces it directly with
    /// 0D/07, without a preset change first.
    /// </summary>
    internal const CustomPerformanceLevel SynapseCpuOverclockLevel = (CustomPerformanceLevel)4;

    internal static byte[] CreateQueryPayload(CustomPerformanceDomain domain)
    {
        ValidateDomain(domain);
        return [PerformanceClass, (byte)domain, 0x00];
    }

    /// <summary>
    /// Decodes a level the firmware can store. For the CPU that includes Boost and
    /// <see cref="SynapseCpuOverclockLevel"/>, which Synapse can leave behind; decoding one
    /// does not make it a level this model offers.
    /// </summary>
    internal static bool TryDecodeQuery(
        ReadOnlySpan<byte> payload,
        CustomPerformanceDomain expectedDomain,
        out CustomPerformanceLevel level)
    {
        level = default;
        if (!Enum.IsDefined(expectedDomain)
            || payload.Length != 3
            || payload[0] != PerformanceClass
            || payload[1] != (byte)expectedDomain)
        {
            return false;
        }

        return payload[2] switch
        {
            0x00 => Assign(CustomPerformanceLevel.Low, out level),
            0x01 => Assign(CustomPerformanceLevel.Medium, out level),
            0x02 => Assign(CustomPerformanceLevel.High, out level),
            0x03 when expectedDomain == CustomPerformanceDomain.Cpu => Assign(CustomPerformanceLevel.Boost, out level),
            0x04 when expectedDomain == CustomPerformanceDomain.Cpu => Assign(SynapseCpuOverclockLevel, out level),
            _ => false,
        };
    }

    private static bool Assign(
        CustomPerformanceLevel value,
        out CustomPerformanceLevel level)
    {
        level = value;
        return true;
    }

    private static void ValidateDomain(CustomPerformanceDomain domain)
    {
        if (!Enum.IsDefined(domain))
        {
            throw new ArgumentOutOfRangeException(nameof(domain));
        }
    }
}
