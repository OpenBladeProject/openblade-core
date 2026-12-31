using System.Globalization;

namespace OpenBlade.NativeCustody;

// The sealed launches of a native generation
// (docs/windows-native-package-epochs.md, "Sealed runs"). The native Service
// seals old drained launches (native_package/sealed_launches.rs) into files
// that keep the process of each. Both records of a drained launch follow from
// the generation's own identity and that process, so the caller derives them
// and this checks them against the digest that was sealed. Setup only reads.
internal static class NativeSealedLaunches
{
    // Where the Service writes a sealed file before it renames it. Never evidence.
    internal const string StageName = "launches.pending";
    internal const int MaximumFiles = 2048;
    private const string Header = "OpenBlade.NativeDrainedLaunches.v1";
    private const string Ending = "Drained ";
    internal const int MaximumLaunches = 64;

    internal static int? Number(string name) => NativeSealedFileName.Number(name, "launches-");

    // The launches of sealed file `number` by the end of their record names,
    // with the digests of both records. `derive` returns the launch and drain
    // records of a process.
    internal static List<(string Name, string Launch, string Drain)> Read(byte[] bytes, int number, string epoch, Func<uint, long, (byte[] Launch, byte[] Drain)> derive)
    {
        string[] f = NativeCanonical.ParseLines(bytes, Header, bytes.Count(b => b == 10));
        int count = f.Length - 4;
        if (count is < 1 or > MaximumLaunches || f[0] != epoch || f[1] != Text(number) || f[2] != Text(count)) { throw Denied(); }
        var launches = new List<(string Name, string Launch, string Drain)>(count);
        foreach (string line in f[4..])
        {
            // Drained is the only ending a launch line can name.
            string[] process = line.StartsWith(Ending, StringComparison.Ordinal) ? line[Ending.Length..].Split(':') : [];
            if (process.Length != 2 || !uint.TryParse(process[0], NumberStyles.None, CultureInfo.InvariantCulture, out uint pid) || pid == 0
                || !long.TryParse(process[1], NumberStyles.None, CultureInfo.InvariantCulture, out long created) || created == 0
                || line != Ending + Text(pid) + ":" + Text(created)) { throw Denied(); }
            string name = Text(pid) + "-" + Text(created) + ".bin";
            if (launches.Count != 0 && string.CompareOrdinal(launches[^1].Name, name) >= 0) { throw Denied(); }
            var (launch, drain) = derive(pid, created);
            launches.Add((name, NativeCanonical.Digest(launch), NativeCanonical.Digest(drain)));
        }
        string set = NativeCanonical.Digest(NativeCanonical.Lines("OpenBlade.NativeDrainedLaunchSet.v1", [.. launches.SelectMany(l => new[] { l.Launch, l.Drain })]));
        return f[3] == set ? launches : throw Denied();
    }
    private static string Text(long value) => value.ToString(CultureInfo.InvariantCulture);
    private static IOException Denied() => new("A sealed native launch file is malformed or differs from the launches it names.");
}
