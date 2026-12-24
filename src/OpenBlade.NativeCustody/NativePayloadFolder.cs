namespace OpenBlade.NativeCustody;

// The folder of a bundle's payload that holds the native inventory and role images.
// Setup leaves it out of Program Files; the package reader takes the images from the
// authenticated bundle. Both use this one name.
internal static class NativePayloadFolder
{
    internal const string Name = "native";
}
