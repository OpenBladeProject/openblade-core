using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

internal static class HyperBoostValidationPower
{
    internal static bool IsAdmittedFullPower(AdapterPowerState state) =>
        state is AdapterPowerState.FullPower280W
            or AdapterPowerState.FullPower330W
            or AdapterPowerState.SufficientExternal;

    internal static bool IsAdmittedLimitedExternalPower(AdapterPowerState state) => state is
        AdapterPowerState.LimitedExternal or AdapterPowerState.UsbCPower45W
        or AdapterPowerState.UsbCPower60W or AdapterPowerState.UsbCPower65W
        or AdapterPowerState.UsbCPower80W or AdapterPowerState.UsbCPower90W
        or AdapterPowerState.UsbCPower100W;
}
