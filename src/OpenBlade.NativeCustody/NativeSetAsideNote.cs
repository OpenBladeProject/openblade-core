using System.Globalization;
using System.Runtime.Versioning;

namespace OpenBlade.NativeCustody;

// Setup set damaged native records aside: the store holds these two notes and
// nothing else. Native ran, and what it left on the laptop is not known. The
// second note is published last, so the first one alone is an unfinished move.
[SupportedOSPlatform("windows")]
internal sealed record NativeSetAsideNote(string Id, string Time, string Reason)
{
    internal const string FileName = "set-aside.bin", DoneFileName = "set-aside-done.bin";
    private const string Header = "OpenBlade.NativeSetAside.v1", DoneHeader = "OpenBlade.NativeSetAsideDone.v1";
    private const string TimeFormat = "yyyy-MM-dd'T'HH:mm:ss'Z'";

    internal static NativeSetAsideNote Create(string id, DateTimeOffset now, string reason) =>
        new(id, now.UtcDateTime.ToString(TimeFormat, CultureInfo.InvariantCulture), reason);
    internal static bool IsTime(string value) => DateTime.TryParseExact(value, TimeFormat, CultureInfo.InvariantCulture, DateTimeStyles.None, out _);
    internal byte[] Encode() => NativeCanonical.Lines(Header, Id, Time, Reason);
    internal byte[] EncodeDone() => NativeCanonical.Lines(DoneHeader, Id, NativeCanonical.Digest(Encode()));

    // Null when neither note exists: the store is judged as it always was. A
    // note that is alone, damaged or beside any other entry refuses.
    internal static NativeSetAsideNote? Read(WindowsNativeEpochFiles files)
    {
        byte[]? begun = ManagedMailboxRecovery.ReadOptional(files, Path.Combine(files.Root, FileName));
        byte[]? done = ManagedMailboxRecovery.ReadOptional(files, Path.Combine(files.Root, DoneFileName));
        if (begun is null && done is null) { return null; }
        if (begun is null || done is null || Directory.EnumerateFileSystemEntries(files.Root).Take(3).Count() != 2)
        { throw new NativeSetAsideUnfinishedException(); }
        var note = Decode(begun);
        return done.AsSpan().SequenceEqual(note.EncodeDone()) ? note : throw new NativeSetAsideUnfinishedException();
    }

    // The first note of a move that Setup began and did not finish. Null when
    // none was begun, or when it was finished.
    internal static NativeSetAsideNote? ReadUnfinished(WindowsNativeEpochFiles files)
    {
        byte[]? begun = ManagedMailboxRecovery.ReadOptional(files, Path.Combine(files.Root, FileName));
        return begun is null || WindowsNativeEpochFiles.Present(Path.Combine(files.Root, DoneFileName)) ? null : Decode(begun);
    }

    private static NativeSetAsideNote Decode(byte[] begun)
    {
        NativeSetAsideNote note;
        try
        {
            string[] fields = NativeCanonical.ParseLines(begun, Header, 4);
            note = new(fields[0], fields[1], fields[2]);
        }
        catch (InvalidDataException error) { throw new NativeSetAsideUnfinishedException(error); }
        return NativeCanonical.IsHex(note.Id, 32) && !string.IsNullOrWhiteSpace(note.Reason) && IsTime(note.Time)
            ? note : throw new NativeSetAsideUnfinishedException();
    }
}

// The two notes are not both there and whole, or not alone. Setup has its own text for it.
internal sealed class NativeSetAsideUnfinishedException(Exception? cause = null)
    : IOException("Setup has not finished setting the damaged native records aside. Run Setup again.", cause);
