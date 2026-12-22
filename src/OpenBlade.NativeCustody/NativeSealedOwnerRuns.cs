using System.Globalization;
using System.Text;

namespace OpenBlade.NativeCustody;

// The sealed owner runs of a native history
// (docs/windows-native-package-epochs.md, "Sealed runs"). The native Service
// seals old closed runs (owner_seal.rs) into files that keep what each run was:
// its generation, process and nonce. The four records of a closed run follow
// from that, their sequence and the record before them, so this derives the
// exact bytes that were sealed (native_owner_record/sealed.rs), and
// NativeOwnerCustody admits them as it admits record files. Setup only reads.
internal static class NativeSealedOwnerRuns
{
    // Where the Service writes a sealed file before it renames it. Never evidence.
    internal const string StageName = "owner-runs.pending";
    internal const int MaximumFiles = 2048;
    private const string Header = "OpenBlade.NativeOwnerRuns.v1";
    private const string Prefix = "owner-runs-";
    private const int MaximumRuns = 64;
    private static readonly string[] Phases = ["Reserved", "Active", "Retiring", "Retired"];

    // The number a sealed file's name carries, null for any other name.
    internal static int? Number(string name) => NativeSealedFileName.Number(name, Prefix);
    internal static string Name(int number) => $"{Prefix}{number:D20}.bin";

    // The records that sealed file `number` stands for, in order.
    internal static List<byte[]> Records(byte[] bytes, int number)
    {
        string[] f = NativeCanonical.ParseLines(bytes, Header, bytes.Count(b => b == 10));
        if (f.Length < 7 || !ulong.TryParse(f[1], NumberStyles.None, CultureInfo.InvariantCulture, out ulong sequence) || sequence == 0) { throw Denied(); }
        // Each run is its generation, process and nonce.
        var runs = new List<(string Generation, string Process, string Nonce)>();
        string? generation = null;
        foreach (string line in f[7..])
        {
            string[] part = line.Split(' ');
            if (part is ["Generation", _, _]) { generation = line; }
            // Retired is the only ending a run line can name.
            else if (part is ["Retired", _, _] && generation is not null) { runs.Add((generation, part[1], part[2])); }
            else { throw Denied(); }
        }
        if (runs.Count is 0 or > MaximumRuns) { throw Denied(); }
        // One spelling for each content: canonical numbers and one Generation
        // line exactly where the generation changes.
        var canonical = new StringBuilder($"{Header}\n{Text(number)}\n{Text(sequence)}\n{f[2]}\n{Text(checked(sequence + (ulong)(runs.Count * Phases.Length) - 1))}\n{f[4]}\n{f[5]}\n{Text(runs.Count)}\n");
        for (int i = 0; i < runs.Count; i++)
        {
            if (i == 0 || runs[i].Generation != runs[i - 1].Generation) { canonical.Append(runs[i].Generation).Append('\n'); }
            canonical.Append(CultureInfo.InvariantCulture, $"Retired {runs[i].Process} {runs[i].Nonce}\n");
        }
        if (!bytes.AsSpan().SequenceEqual(Encoding.ASCII.GetBytes(canonical.ToString()))) { throw Denied(); }
        var records = new List<byte[]>(runs.Count * Phases.Length);
        string predecessor = f[2];
        foreach (var run in runs)
        {
            string[] identity = run.Generation.Split(' ');
            foreach (string phase in Phases)
            {
                byte[] record = NativeCanonical.Lines("OpenBlade.NativeOwner.v1", phase, Text(sequence++), predecessor, f[5], identity[1], identity[2], run.Process, run.Nonce);
                records.Add(record);
                predecessor = NativeCanonical.Digest(record);
            }
        }
        // The records end in the digest the file names, so a changed line
        // anywhere is refused here.
        return predecessor == f[4] ? records : throw Denied();
    }
    private static string Text(ulong value) => value.ToString(CultureInfo.InvariantCulture);
    private static string Text(int value) => value.ToString(CultureInfo.InvariantCulture);
    private static IOException Denied() => new("A sealed native owner file is malformed or differs from the runs it names.");
}

// The names of sealed files: a prefix and the file's number, from 1.
internal static class NativeSealedFileName
{
    internal static int? Number(string name, string prefix) =>
        name.StartsWith(prefix, StringComparison.Ordinal) && name.EndsWith(".bin", StringComparison.Ordinal)
        && int.TryParse(name.AsSpan(prefix.Length, Math.Max(0, name.Length - prefix.Length - 4)), NumberStyles.None, CultureInfo.InvariantCulture, out int number)
        && number > 0 && name == $"{prefix}{number:D20}.bin" ? number : null;
}
