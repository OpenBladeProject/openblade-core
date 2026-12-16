using System.Collections.Concurrent;
using System.Runtime.InteropServices;

namespace OpenBlade.SessionAgent;

/// <summary>
/// Recognizes keyboard-type Raw Input collections that belong to the laptop's
/// own ACPI platform, such as the Intel HID event filter and the Windows button
/// converter it feeds. They report system buttons, not typed keys, so they are
/// not a second keyboard for the default Fn layer's exclusive-keyboard check.
/// </summary>
internal static class PlatformKeyboardDevice
{
    private const int CrSuccess = 0;
    private const int MaximumDepth = 16;
    private const int MaximumCachedDevices = 32;

    // The topology check runs inside the low-level keyboard hook. A present
    // device instance keeps its ancestry, so confirmed answers are cached by
    // interface path; failures are never cached.
    private static readonly ConcurrentDictionary<string, bool> Classified =
        new(StringComparer.OrdinalIgnoreCase);

    /// <summary>
    /// True when <paramref name="ancestors"/>, starting with the keyboard's own
    /// device instance, is a HID collection whose first transport ancestor is
    /// an ACPI device. HID and button-converter nodes in between are skipped.
    /// USB, Bluetooth, PS/2, root-enumerated and software keyboards never match.
    /// </summary>
    internal static bool IsPlatformAncestry(IReadOnlyList<string> ancestors)
    {
        if (ancestors.Count < 2 || !HasEnumerator(ancestors[0], "HID"))
        {
            return false;
        }
        for (int index = 1; index < ancestors.Count; index++)
        {
            string ancestor = ancestors[index];
            if (HasEnumerator(ancestor, "HID") || HasEnumerator(ancestor, "ButtonConverter"))
            {
                continue;
            }
            return HasEnumerator(ancestor, "ACPI");
        }
        return false;
    }

    /// <summary>
    /// Converts a Raw Input device interface path to its device instance ID,
    /// for example <c>\\?\HID#INTC816&amp;Col01#3&amp;0&amp;0000#{guid}</c> to
    /// <c>HID\INTC816&amp;Col01\3&amp;0&amp;0000</c>. Returns null for any other shape.
    /// </summary>
    internal static string? TryGetInstanceId(string? interfacePath)
    {
        if (string.IsNullOrEmpty(interfacePath))
        {
            return null;
        }
        string path;
        if (interfacePath.StartsWith(@"\\?\", StringComparison.Ordinal)
            || interfacePath.StartsWith(@"\??\", StringComparison.Ordinal))
        {
            path = interfacePath[4..];
        }
        else
        {
            return null;
        }
        int classGuid = path.LastIndexOf("#{", StringComparison.Ordinal);
        if (classGuid <= 0 || !path.EndsWith('}'))
        {
            return null;
        }
        string instance = path[..classGuid].Replace('#', '\\');
        return instance.Split('\\').Length == 3 ? instance : null;
    }

    /// <summary>
    /// Reads the present device's ancestry from Configuration Manager. Returns
    /// null when the device or any ancestor cannot be read.
    /// </summary>
    internal static bool? IsPlatformDevice(string? interfacePath)
    {
        if (interfacePath is not null && Classified.TryGetValue(interfacePath, out bool cached))
        {
            return cached;
        }
        bool? classified = ReadPlatformDevice(interfacePath);
        if (classified is { } known && interfacePath is not null)
        {
            if (Classified.Count >= MaximumCachedDevices)
            {
                Classified.Clear();
            }
            Classified[interfacePath] = known;
        }
        return classified;
    }

    private static bool? ReadPlatformDevice(string? interfacePath)
    {
        if (TryGetInstanceId(interfacePath) is not { } instanceId
            || CM_Locate_DevNode(out uint node, instanceId, 0) != CrSuccess)
        {
            return null;
        }
        List<string> ancestors = [];
        for (int depth = 0; depth < MaximumDepth; depth++)
        {
            if (TryGetDeviceId(node) is not { } id)
            {
                return null;
            }
            ancestors.Add(id);
            if (CM_Get_Parent(out node, node, 0) != CrSuccess)
            {
                break;
            }
        }
        return IsPlatformAncestry(ancestors);
    }

    private static bool HasEnumerator(string instanceId, string enumerator) =>
        instanceId.Length > enumerator.Length
        && instanceId[enumerator.Length] == '\\'
        && instanceId.StartsWith(enumerator, StringComparison.OrdinalIgnoreCase);

    private static string? TryGetDeviceId(uint node)
    {
        if (CM_Get_Device_ID_Size(out uint size, node, 0) != CrSuccess || size == 0 || size > 1024)
        {
            return null;
        }
        char[] buffer = new char[size + 1];
        if (CM_Get_Device_ID(node, buffer, (uint)buffer.Length, 0) != CrSuccess)
        {
            return null;
        }
        int end = Array.IndexOf(buffer, '\0');
        return new string(buffer, 0, end < 0 ? buffer.Length : end);
    }

    [DllImport("cfgmgr32.dll", EntryPoint = "CM_Locate_DevNodeW", CharSet = CharSet.Unicode)]
    private static extern int CM_Locate_DevNode(out uint node, string deviceId, uint flags);

    [DllImport("cfgmgr32.dll", EntryPoint = "CM_Get_Parent")]
    private static extern int CM_Get_Parent(out uint parent, uint node, uint flags);

    [DllImport("cfgmgr32.dll", EntryPoint = "CM_Get_Device_ID_Size")]
    private static extern int CM_Get_Device_ID_Size(out uint size, uint node, uint flags);

    [DllImport("cfgmgr32.dll", EntryPoint = "CM_Get_Device_IDW", CharSet = CharSet.Unicode)]
    private static extern int CM_Get_Device_ID(uint node, char[] buffer, uint length, uint flags);
}
