using System.Globalization;
using System.Text.Json;

namespace OpenBlade.NativeCustody;

// What the last native owner left standing, however its run ended: state of the
// owner directory as a whole, which a later native owner takes over and may clear.
// A record that holds any of it is schema 2. A run that did not end cleanly leaves
// its own items beside it (WindowsNativeHandback), and only those join its
// retirement proof: they never change again, and this may.
// DriverMode is Owned or the intent whose outcome is unknown. OwnedHyperBoost is
// the confirmed entry that no later row ended.
internal sealed record NativeHandbackStanding(NativeHandbackOneShot? OneShot, NativeDriverModeState? DriverMode, NativeHandbackItem? OwnedHyperBoost)
{
    internal static readonly NativeHandbackStanding None = new(null, null, null);
    internal static readonly string[] Names = ["oneShot", "driverMode", "ownedHyperBoost"];
    internal bool IsEmpty => OneShot is null && DriverMode is null && OwnedHyperBoost is null;

    internal string[] Lines => [
        OneShot is null ? "none" : string.Join(',', OneShot.Identity, OneShot.StartupAnimation?.ToString() ?? "-",
            OneShot.FunctionKeyPrimary?.ToString(CultureInfo.InvariantCulture) ?? "-", OneShot.GamingMode?.ToString() ?? "-"),
        DriverMode?.ToString() ?? "none",
        WindowsNativeHandback.Line(OwnedHyperBoost)];

    internal void Write(Utf8JsonWriter w)
    {
        w.WritePropertyName("oneShot");
        if (OneShot is null) { w.WriteNullValue(); }
        else
        {
            void Flag(string name, bool? value) { if (value is { } flag) { w.WriteBoolean(name, flag); } else { w.WriteNull(name); } }
            w.WriteStartObject();
            w.WriteString("identity", OneShot.Identity);
            Flag("startupAnimation", OneShot.StartupAnimation);
            if (OneShot.FunctionKeyPrimary is { } mode) { w.WriteNumber("functionKeyPrimary", mode); } else { w.WriteNull("functionKeyPrimary"); }
            Flag("gamingMode", OneShot.GamingMode);
            w.WriteEndObject();
        }
        w.WriteString("driverMode", DriverMode?.ToString());
        WindowsNativeHandback.WriteItem(w, "ownedHyperBoost", OwnedHyperBoost);
    }

    // Strict, as the rest of the record: schema 2 always holds at least one of them.
    internal static NativeHandbackStanding Parse(JsonElement e)
    {
        var standing = new NativeHandbackStanding(ParseOneShot(e.GetProperty("oneShot")),
            e.GetProperty("driverMode").ValueKind == JsonValueKind.Null ? null : WindowsNativeHandback.Text(e, "driverMode") switch
            {
                nameof(NativeDriverModeState.AcquireIntent) => NativeDriverModeState.AcquireIntent,
                nameof(NativeDriverModeState.Owned) => NativeDriverModeState.Owned,
                nameof(NativeDriverModeState.ReleaseIntent) => NativeDriverModeState.ReleaseIntent,
                _ => throw WindowsNativeHandback.Invalid(),
            }, WindowsNativeHandback.Item(e.GetProperty("ownedHyperBoost"), "ownedHyperBoost"));
        return standing.IsEmpty ? throw WindowsNativeHandback.Invalid() : standing;
    }
    private static NativeHandbackOneShot? ParseOneShot(JsonElement e)
    {
        if (e.ValueKind == JsonValueKind.Null) { return null; }
        WindowsNativeHandback.Members(e, "identity", "startupAnimation", "functionKeyPrimary", "gamingMode");
        var oneShot = new NativeHandbackOneShot(WindowsNativeHandback.Text(e, "identity"), WindowsNativeHandback.Flag(e, "startupAnimation"),
            WindowsNativeHandback.Number(e, "functionKeyPrimary"), WindowsNativeHandback.Flag(e, "gamingMode"));
        return oneShot.IsValid ? oneShot : throw WindowsNativeHandback.Invalid();
    }
}
