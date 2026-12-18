namespace OpenBlade.SessionAgent.Tests;

public sealed class PlatformKeyboardDeviceTests
{
    public static TheoryData<string[], bool> Ancestries => new()
    {
        // Intel HID event filter, as enumerated on an RZ09-0581.
        { [@"HID\INTC816&COL01\3&8349EB0&0&0000", @"ACPI\INTC10CC\2&DABA3FF&2", @"ACPI_HAL\PNP0C08\0"], true },
        // The Windows button converter fed by that filter.
        {
            [
                @"HID\CONVERTEDDEVICE&COL01\5&2603792D&0&0000",
                @"ButtonConverter\ConvertedDevice\4&1FD72D17&0&0",
                @"HID\INTC816&Col12\3&8349EB0&0&0011",
                @"ACPI\INTC10CC\2&DABA3FF&2",
            ],
            true
        },
        // USB keyboards, including Razer accessories.
        { [@"HID\VID_1532&PID_0F43&MI_01&COL01\8&34AFBC95&0&0000", @"USB\VID_1532&PID_0F43&MI_01\7&1", @"USB\VID_1532&PID_0F43\6&1"], false },
        // Bluetooth keyboards.
        { [@"HID\{00001124-0000-1000-8000-00805F9B34FB}_VID&0002046D_PID&B342&COL01\9&1", @"BTHENUM\{00001124}\8&1", @"BTH\MS_BTHBRB\7&1"], false },
        // Software and virtual keyboards.
        { [@"HID\VHF_KEYBOARD\1&2", @"ROOT\VHFKEYBOARD\0000"], false },
        { [@"HID\VIRTUAL\1", @"SWD\VIRTUAL\1"], false },
        // A PS/2 keyboard is ACPI-enumerated but is a real keyboard, not HID.
        { [@"ACPI\PNP0303\4&1", @"ACPI\PNP0A08\0"], false },
        // Converter or HID chains that never reach a transport stay unknown.
        { [@"HID\CONVERTEDDEVICE&COL01\5&1", @"ButtonConverter\ConvertedDevice\4&1"], false },
        { [@"HID\INTC816&COL01\3&1"], false },
        { [], false },
        // Enumerator matching is exact, not a prefix of a longer name.
        { [@"HIDX\INTC816\1", @"ACPI\INTC10CC\2"], false },
        { [@"HID\INTC816\1", @"ACPIX\INTC10CC\2"], false },
    };

    [Theory]
    [MemberData(nameof(Ancestries))]
    public void OnlyHidCollectionsOnAnAcpiTransportArePlatformDevices(string[] ancestors, bool expected)
    {
        Assert.Equal(expected, PlatformKeyboardDevice.IsPlatformAncestry(ancestors));
    }

    [Theory]
    [InlineData(
        @"\\?\HID#INTC816&Col01#3&8349eb0&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"HID\INTC816&Col01\3&8349eb0&0&0000")]
    [InlineData(
        @"\??\HID#ConvertedDevice&Col01#5&2603792d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"HID\ConvertedDevice&Col01\5&2603792d&0&0000")]
    public void ConvertsRawInputInterfacePathsToInstanceIds(string path, string expected)
    {
        Assert.Equal(expected, PlatformKeyboardDevice.TryGetInstanceId(path));
    }

    [Theory]
    [InlineData(null)]
    [InlineData("")]
    [InlineData(@"HID#INTC816&Col01#3&1#{884b96c3}")]
    [InlineData(@"\\?\HID#INTC816&Col01#3&1")]
    [InlineData(@"\\?\#{884b96c3}")]
    [InlineData(@"\\?\HID#INTC816#{884b96c3}")]
    [InlineData(@"\\?\HID#A#B#C#{884b96c3}")]
    public void RejectsOtherPathShapes(string? path)
    {
        Assert.Null(PlatformKeyboardDevice.TryGetInstanceId(path));
    }
}
