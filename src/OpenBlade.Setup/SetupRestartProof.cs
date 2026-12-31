using Microsoft.Win32;
using OpenBlade.Platform;

namespace OpenBlade.Setup;

// The two signs of a restart that Setup can read, and the mark it leaves for one.
internal interface ISetupRestartSigns
{
    // Which start of Windows this is.
    string ReadBoot();
    // The mark lives as long as this start of Windows, or null.
    string? ReadMark();
    void SetMark(string value);
    void ClearMark();
}

internal static class SetupRestartProof
{
    // Both signs have to agree. "Shut down" with Fast Startup keeps the mark. A
    // changed clock changes the time of the start, and leaves the mark. A mark
    // that somebody deleted leaves the time of the start.
    internal static bool HasRestartedSince(this ISetupRestartSigns signs, string boot) =>
        signs.ReadMark() is null && !string.Equals(signs.ReadBoot(), boot, StringComparison.Ordinal);
}

internal sealed class WindowsSetupRestartSigns(RegistryHive hive = RegistryHive.LocalMachine, string keyPath = WindowsSetupRestartSigns.KeyPath) : ISetupRestartSigns
{
    // Windows keeps a volatile key in memory. It saves that memory for Fast
    // Startup and drops it at a restart.
    internal const string KeyPath = @"SOFTWARE\OpenBlade.SetAsideRequest";
    private const string ValueName = "Id";

    public string ReadBoot() => WindowsBootIdentity.Read();

    public string? ReadMark()
    {
        using RegistryKey machine = OpenMachine();
        using RegistryKey? key = machine.OpenSubKey(keyPath, writable: false);
        return key is null ? null : key.GetValue(ValueName) as string ?? string.Empty;
    }

    public void SetMark(string value)
    {
        ClearMark();
        using RegistryKey machine = OpenMachine();
        using RegistryKey key = machine.CreateSubKey(keyPath, RegistryKeyPermissionCheck.ReadWriteSubTree, RegistryOptions.Volatile);
        key.SetValue(ValueName, value, RegistryValueKind.String);
    }

    public void ClearMark()
    {
        using RegistryKey machine = OpenMachine();
        machine.DeleteSubKeyTree(keyPath, throwOnMissingSubKey: false);
    }

    private RegistryKey OpenMachine() => RegistryKey.OpenBaseKey(hive, RegistryView.Registry64);
}
