// Setup compiles this source too.
namespace OpenBlade.Service;

// The files of releases that knew one user only. They sit in the machine data
// folder itself. UserConfigurationRepository copies them once, at the first
// start with their owner signed in, and leaves the originals in place.
internal static class SingleUserSettings
{
    internal const string OwnerFile = "authorized-user.sid";
    internal const string UsersFolder = "users";
    internal const string MovedMarker = ".legacy-migration-complete";
    internal const string Profiles = "profiles.json";
    internal const string Preferences = "battery-preferences.json";
    internal const string Commit = "battery-configuration.commit.json";
    internal const string Overrides = "manual-overrides.json";
    internal static readonly string[] Documents = [Profiles, Preferences, Commit, Overrides];

    internal static bool BelongTo(string ownerFileText, string sid) =>
        string.Equals(ownerFileText.Trim(), sid, StringComparison.OrdinalIgnoreCase);
}
