using System.Globalization;
using System.Text;

namespace OpenBlade.NativeCustody;

// The records of the native store by the first line that names them, and the
// kind of each field. A reader that has already refused a store uses this to
// tell a broken record from one of another version; no record is admitted here.
//
// A name and version fix the number of fields and the shape of each. A record
// with fewer fields is cut, and a field that has not that shape is broken for
// every version. No crash adds a line or a word, and nothing stops a later build
// from doing it under the same version, so neither more lines nor an unknown word
// nor a larger count than this build reads is damage.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal static class NativeRecordFormat
{
    private const int LongestFirstLine = 128;
    private delegate NativeSight? Field(string value);
    // Rest is the kind of the lines after the fields, of which there is at least one.
    private sealed record Format(Field[] Fields, Field? Rest = null);

    internal static IReadOnlyCollection<string> KnownForTests => Formats.Keys;

    // What is wrong with the first line, or null: it names one of `names` in a
    // version that this build reads. No line at all is the only proof of damage.
    internal static NativeSight? FirstLine(byte[] bytes, params string[] names)
    {
        if (NameOf(bytes) is not { } line) { return NativeSight.NoFirstLine; }
        return Formats.ContainsKey(line) && names.Contains(line["OpenBlade.".Length..line.LastIndexOf('.')], StringComparer.Ordinal)
            && (NativePackageRecipe.AdmitsGuardian || !NativePackageRecipe.NamesGuardian(line)) ? null : NativeSight.UnknownFormat;
    }

    // What is wrong with the record, or null and its fields.
    internal static (NativeSight? Sight, string[] Fields) Look(byte[] bytes, params string[] names)
    {
        if (FirstLine(bytes, names) is { } unnamed) { return (unnamed, []); }
        if (bytes.Length > NativeCanonical.MaximumRecordBytes) { return (NativeSight.UnknownFormat, []); }
        if (bytes[^1] != 10 || bytes.Any(b => b != 10 && b is < 0x20 or > 0x7e)) { return (NativeSight.Broken, []); }
        string[] fields = Encoding.ASCII.GetString(bytes).Split('\n')[1..^1];
        var format = Formats[NameOf(bytes)!];
        int named = format.Fields.Length;
        if (fields.Length < named || format.Rest is not null && fields.Length == named) { return (NativeSight.Broken, []); }
        // An empty line more is no field of any version.
        if (format.Rest is null && fields.Length > named) { return (fields[named..].Contains("") ? NativeSight.Broken : NativeSight.UnknownFormat, []); }
        NativeSight?[] seen = [.. fields.Select((field, at) => at < named ? format.Fields[at](field) : format.Rest!(field))];
        NativeSight? sight = seen.Contains(NativeSight.UnknownFormat) ? NativeSight.UnknownFormat : seen.Contains(NativeSight.Broken) ? NativeSight.Broken : null;
        return (sight, sight is null ? fields : []);
    }

    // The first line, if it is complete and has the form that every version keeps.
    internal static string? NameOf(byte[] bytes)
    {
        int end = bytes.AsSpan(0, Math.Min(bytes.Length, LongestFirstLine)).IndexOf((byte)10);
        if (end < 0) { return null; }
        string[] part = Encoding.Latin1.GetString(bytes, 0, end).Split('.');
        return part is ["OpenBlade", { Length: > 0 } name, ['v', .. { Length: > 0 } version]] && name.All(char.IsAsciiLetterOrDigit) && version.All(char.IsAsciiDigit)
            ? string.Join('.', part) : null;
    }

    private static NativeSight? If(bool whole) => whole ? null : NativeSight.Broken;
    private static Field Hex(int length) => value => If(NativeCanonical.IsHex(value, length));
    private static Field Word(params string[] known) => value => known.Contains(value, StringComparer.Ordinal) ? null : NativeSight.UnknownFormat;
    private static Field Role(string role) => value => If(value.Length == 65 + role.Length && value.EndsWith("-" + role, StringComparison.Ordinal) && NativeCanonical.IsHex(value[..64], 64));
    private static NativeSight? Text(string value) => null;
    private static NativeSight? Number(string value) =>
        If(ulong.TryParse(value, NumberStyles.None, CultureInfo.InvariantCulture, out ulong number) && number.ToString(CultureInfo.InvariantCulture) == value);
    private static Field UpTo(int bound) => value => Number(value) ?? (ulong.Parse(value, CultureInfo.InvariantCulture) > (ulong)bound ? NativeSight.UnknownFormat : null);
    private static NativeSight? Process(string value) => value.Split(':') is [var pid, var created] ? Number(pid) ?? Number(created) : NativeSight.Broken;
    private static NativeSight? Identifier(string value) => If(Guid.TryParseExact(value, "D", out var id) && id.ToString("D") == value);
    private static NativeSight? Base64(string value) => If(Decode(value) is { Length: > 0 });
    private static NativeSight? FourIds(string value) =>
        If(value.Split(',') is { Length: 4 } ids && ids.All(id => Number(id) is null && byte.TryParse(id, NumberStyles.None, CultureInfo.InvariantCulture, out _)));

    // A record inside a field. Whatever cut it cut the outer one, so without a
    // first line of its own it is as broken as with a wrong field.
    private static Field Record(string name) => value => Decode(value) is not { } bytes ? NativeSight.Broken
        : Look(bytes, name).Sight is { } sight ? sight == NativeSight.UnknownFormat ? sight : NativeSight.Broken : null;
    // The build of a role image. One with features that this build does not know
    // comes from another version.
    private static Field Build(string role) => value =>
    {
        if (Record("NativeArtifactRecord")(value) is { } sight) { return sight; }
        byte[] bytes = Decode(value)!;
        string[] f = Look(bytes, "NativeArtifactRecord").Fields;
        return f[1] != role ? NativeSight.Broken : NativeArtifact.AdmitsBuild(f) ? null : NativeSight.UnknownFormat;
    };
    private static byte[]? Decode(string value)
    {
        byte[] bytes = new byte[value.Length];
        return Convert.TryFromBase64String(value, bytes, out int length) ? bytes[..length] : null;
    }

    private static NativeSight? SealedRun(string value) => value.Split(' ') switch
    {
        ["Generation", var epoch, var service] => Hex(32)(epoch) ?? Role("service")(service),
        ["Retired" or "Reserved", var process, var nonce] => Process(process) ?? Hex(64)(nonce),
        ["Generation" or "Retired" or "Reserved", ..] => NativeSight.Broken,
        _ => NativeSight.UnknownFormat,
    };
    private static NativeSight? SealedLaunch(string value) => value.Split(' ') switch
    {
        ["Drained", var process] => Process(process),
        ["Drained", ..] => NativeSight.Broken,
        _ => NativeSight.UnknownFormat,
    };

    private static readonly Field Epoch = Hex(32), Digest = Hex(64), Service = Role("service"),
        Phase = Word(Enum.GetNames<NativeEpochPhase>()), Submission = Word("submission-retained", "never-submitted"),
        Attempts = Word("no-admitted-metadata-attempt", "metadata-attempts-classified", "all-metadata-attempts-drained"),
        Outcome = Word([NativeHandbackResolution.Unresolved, .. NativeHandbackResolution.Outcomes]), Reported = Word(NativeHandbackResolution.Unresolved, "reported"),
        DriverMode = Word(Enum.GetNames<NativeDriverModeState>()), ThermalRows = Word(WindowsNativeThermalHistory.Contract);
    private static readonly Field[] EpochRecord = [Phase, Epoch, Digest, Number, Epoch, Digest, Epoch, Service, Role("agent"), Digest, Digest],
        Package = [Text, Epoch, Digest, Number, Digest, Digest, Digest, Digest, Build("service"), Build("agent")],
        Artifact = [Text, Word("service", "agent", NativePackageRecipe.GuardianRole), Text, Text, Text, Text, Text, Number, Digest, Text],
        Attempt = [Epoch, Digest, Number, Number], Handoff = [Digest, Digest, Epoch, Epoch, Epoch, Digest],
        Resolution = [Epoch, Digest, Outcome, Outcome, Outcome, Outcome], Proof = [Epoch, Digest, Digest, Submission, Attempts, Digest],
        StartupOwner = [Epoch, Epoch, Number, Number, Number];

    // What each reader of the store parses. The reader is named where the record has
    // no type of its own.
    private static readonly Dictionary<string, Format> Formats = new(StringComparer.Ordinal)
    {
        ["OpenBlade.NativeRoot.v1"] = new([Word("legacy-store-absent")]),
        ["OpenBlade.NativeEpoch.v1"] = new(EpochRecord),
        ["OpenBlade.NativeEpoch.v2"] = new([.. EpochRecord, Role(NativePackageRecipe.GuardianRole)]),
        ["OpenBlade.NativePackage.v2"] = new([.. Package, Word(NativePackageRecipe.NameIn("OpenBlade.NativePackage.v2")), Digest]),
        ["OpenBlade.NativePackage.v3"] = new([.. Package, Word(NativePackageRecipe.NameIn("OpenBlade.NativePackage.v3")), Digest, Build(NativePackageRecipe.GuardianRole)]),
        ["OpenBlade.NativeArtifactRecord.v1"] = new(Artifact),
        ["OpenBlade.NativeArtifactRecord.v2"] = new([.. Artifact, Text]),
        ["OpenBlade.NativeVerification.v1"] = new([Word(Enum.GetNames<NativeTrustDomain>()), Identifier, Text, Digest, Base64, Digest]),
        ["OpenBlade.NativeStartupOwner.v1"] = new([.. StartupOwner, Text]),
        ["OpenBlade.NativeStartupOwner.v2"] = new([.. StartupOwner, Base64]),
        ["OpenBlade.NativeStartupPolicy.v1"] = new([Epoch, Digest, Service, Word(NativeArtifact.StartupPolicies)]),
        ["OpenBlade.NativeStartupSubmission.v1"] = new([Epoch, Epoch, Digest, Digest, Service]),
        // ManagedMailboxNativeCustody and ManagedMailboxRecovery.Mapping.
        ["OpenBlade.ManagedNativePreparation.v2"] = new([Record("NativeEpoch"), Record("ManagedMailboxEpoch")]),
        ["OpenBlade.ManagedMailboxEpoch.v1"] = new(Handoff),
        ["OpenBlade.ManagedMailboxEpoch.v2"] = new([.. Handoff, Epoch, Digest]),
        // WindowsNativeAttemptHistory and NativeSealedLaunches.
        ["OpenBlade.NativeServiceCustody.v1"] = new([Epoch]),
        ["OpenBlade.NativeServiceLaunch.v1"] = new([Epoch, Digest, Epoch, Digest, Service, Number, Number, Word("0"), Word("LocalSystem-primary-session0"), Base64]),
        ["OpenBlade.NativeTransportDrain.v1"] = new(Attempt),
        ["OpenBlade.NativeStatusDrain.v2"] = new(Attempt),
        ["OpenBlade.NativeAttemptExited.v1"] = new(Attempt),
        ["OpenBlade.NativeDrainedLaunches.v1"] = new([Epoch, Number, UpTo(NativeSealedLaunches.MaximumLaunches), Digest], SealedLaunch),
        ["OpenBlade.NativeHandbackResolution.v1"] = new(Resolution),
        ["OpenBlade.NativeHandbackResolution.v2"] = new([.. Resolution, Word(NativeHandbackResolution.Unresolved, NativeHandbackResolution.Imported), Reported, Reported]),
        // WindowsNativeInstalledSelection.PublishProofSnapshot.
        ["OpenBlade.NativeRetirementProof.v1"] = new(Proof),
        ["OpenBlade.NativeRetirementProof.v2"] = new([.. Proof, Digest]),
        ["OpenBlade.NativeRetirementProof.v3"] = new([.. Proof, Digest, Digest]),
        ["OpenBlade.NativeRetirementProof.v4"] = new([.. Proof, Digest, Digest, Digest]),
        // NativeOwnerCustody and NativeSealedOwnerRuns.
        ["OpenBlade.NativeOwner.v1"] = new([Word("Reserved", "Active", "Retiring", "Retired"), Number, Digest, Epoch, Epoch, Service, Process, Digest]),
        ["OpenBlade.NativeOwnerRuns.v1"] = new([Number, Number, Digest, Number, Digest, Epoch, UpTo(NativeSealedOwnerRuns.MaximumRuns)], SealedRun),
        ["OpenBlade.NativeDriverMode.v1"] = new([Word(NativeDriverModeRecord.Contract), Number, Digest, DriverMode, DriverMode, FourIds]),
        ["OpenBlade.NativeSetAside.v1"] = new([Epoch, value => If(NativeSetAsideNote.IsTime(value)), value => If(!string.IsNullOrWhiteSpace(value))]),
        ["OpenBlade.NativeSetAsideDone.v1"] = new([Epoch, Digest]),
        // WindowsNativeThermalHistory. ThermalActive is the head of its journal.
        ["OpenBlade.ThermalActive.v1"] = new([Number, Digest, ThermalRows]),
        ["OpenBlade.ThermalCheckpoint.v1"] = new([Number, Digest, Digest, Number, Number, ThermalRows]),
        ["OpenBlade.ThermalRoll.v1"] = new([Digest, Digest, Digest, ThermalRows]),
    };
}
