using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

namespace OpenBlade.NativeCustody;

// Moves the records of the installed store, which no version can read, to a
// kept folder. It deletes and rewrites nothing, and writes only the two notes
// of NativeSetAsideNote. Whoever calls it has the user's yes, has proven that
// Windows restarted, and has seen that no OpenBlade program runs; this proves
// again only what the store itself can show.
//
// The first note is published under every lock of the store while the damage
// is still proven. From then on no version of OpenBlade reads the store, and
// each entry is in exactly one of the two places. So a run that stops anywhere
// is finished by the next one.
[SupportedOSPlatform("windows")]
internal static class WindowsNativeSetAside
{
    private const string Lock = "writer.lock";
    // A scanner may hold a file for a moment.
    private const int MoveAttempts = 25, NotSameDevice = 17, FileExists = 80, AlreadyExists = 183;
    private const uint WriteThrough = 0x8;
    private static readonly TimeSpan MoveRetryDelay = TimeSpan.FromMilliseconds(100);

    // Returns the kept folder. `agreed` is the damaged file the user was told.
    internal static string Begin(WindowsNativeEpochFiles files, INativePackageAuthenticator trust, string agreed, DateTimeOffset now)
    {
        RequireInstalled(files);
        using (var examination = WindowsNativeStoreExamination.Hold(files, trust, WindowsNativeStoreExamination.FanStopReservation))
        {
            var answer = examination.Answer;
            if (answer is not { Verdict: NativeStoreVerdict.Damaged, FanStop: NativeFanStopReservation.None } || answer.File != agreed
                || WindowsNativeEpochFiles.Present(Path.Combine(files.Root, NativeSetAsideNote.FileName))
                || WindowsNativeEpochFiles.Present(Path.Combine(files.Root, NativeSetAsideNote.DoneFileName)))
            { throw new NativeSetAsideRefusedException(answer); }
            var note = NativeSetAsideNote.Create(Guid.NewGuid().ToString("N"), now, "damaged:" + agreed);
            Publish(files, note);
        }
        return Finish(files);
    }

    // The kept folder is made before its name is public, so nobody else can have
    // made it. Without the note it is an empty folder that means nothing.
    private static void Publish(WindowsNativeEpochFiles files, NativeSetAsideNote note)
    {
        string kept = files.SetAside(note.Id);
        WindowsNativeEpochFiles.RequireAbsent(kept);
        using var root = files.RetainDirectory(files.Root);
        using (files.RetainSetAside(note.Id, root)) { }
        string first = Path.Combine(files.Root, NativeSetAsideNote.FileName);
        try { files.Publish(first, note.Encode()); }
        catch when (!WindowsNativeEpochFiles.Present(first))
        {
            try { Directory.Delete(kept); }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException) { Trace.TraceWarning("The empty folder {0} could not be removed: {1}", kept, error.Message); }
            throw;
        }
    }

    // Finishes a move that was begun, from wherever it stopped. It refuses before
    // the first change when anything still holds a lock of the store.
    internal static string Finish(WindowsNativeEpochFiles files)
    {
        RequireInstalled(files);
        var note = NativeSetAsideNote.ReadUnfinished(files) ?? throw new NativeSetAsideUnfinishedException();
        string kept = files.SetAside(note.Id);
        using var anchor = WindowsNativeEpochFiles.OpenProtected(WindowsNativeEpochFiles.ManagedHandoffAnchor);
        using var root = files.RetainDirectory(files.Root);
        var writer = files.AcquireExistingWriter();
        using (writer)
        {
            RequireNoHolder(files);
            using var folder = files.RetainSetAside(note.Id, root);
            foreach (string name in Entries(files).Where(name => name != Lock)) { Move(files, Path.Combine(files.Root, name), kept); }
            // They name the records that just moved.
            foreach (string companion in Companions()) { Move(files, companion, kept); }
            // The lock goes last, and nothing makes a new one.
            writer?.Dispose();
            Move(files, Path.Combine(files.Root, Lock), kept);
        }
        if (Entries(files).FirstOrDefault() is { } left) { throw new NativeSetAsideStoppedException(Path.Combine(files.Root, left), inTwoPlaces: false); }
        files.Publish(Path.Combine(files.Root, NativeSetAsideNote.DoneFileName), note.EncodeDone());
        return kept;
    }

    // Every name that this deals with belongs to the installed computer.
    private static void RequireInstalled(WindowsNativeEpochFiles files)
    {
        if (!files.Root.Equals(WindowsNativeEpochFiles.ProductRoot, StringComparison.OrdinalIgnoreCase))
        { throw new InvalidOperationException("Only the installed native store can be set aside."); }
    }

    private static List<string> Entries(WindowsNativeEpochFiles files) =>
        [.. Directory.EnumerateFileSystemEntries(files.Root).Select(path => Path.GetFileName(path))
            .Where(name => name is not (NativeSetAsideNote.FileName or NativeSetAsideNote.DoneFileName)).Order(StringComparer.Ordinal)];

    // An older OpenBlade kept its handoff folder in ProgramData itself, where
    // anyone can create an entry of that name. Only OpenBlade's own is one.
    private static IEnumerable<string> Companions()
    {
        string old = WindowsNativeEpochFiles.LegacyManagedHandoffRoot;
        return [.. WindowsNativeEpochFiles.ManagedHandoffEntries,
            .. WindowsNativeEpochFiles.ObserveStore(old) is NativeStorePresence.Absent or NativeStorePresence.Foreign ? (string[])[] : [old]];
    }

    // A native Service holds its version's lock for as long as it runs, and
    // whoever writes the owner's records holds theirs.
    private static void RequireNoHolder(WindowsNativeEpochFiles files)
    {
        if (WindowsNativeEpochFiles.Present(Path.Combine(files.Root, "owner", Lock))) { files.AcquireOwnerWriter().Dispose(); }
        foreach (string name in Entries(files))
        {
            string custody = Path.Combine(files.Root, name, "attempts", "custody.lock");
            if (WindowsNativeEpochFiles.Present(custody)) { files.AcquireServiceCustody(custody).Dispose(); }
        }
    }

    // One rename on one volume: never a copy, and never over another entry.
    private static void Move(WindowsNativeEpochFiles files, string source, string folder)
    {
        string destination = Path.Combine(folder, Path.GetFileName(source));
        if (!WindowsNativeEpochFiles.Present(source)) { return; }
        if (WindowsNativeEpochFiles.Present(destination)) { throw new NativeSetAsideStoppedException(source, inTwoPlaces: true); }
        for (int attempt = 1; !MoveFileEx(source, destination, WriteThrough); attempt++)
        {
            int error = Marshal.GetLastPInvokeError();
            if (attempt >= MoveAttempts || error is NotSameDevice or FileExists or AlreadyExists)
            { throw new NativeSetAsideStoppedException(source, inTwoPlaces: error is FileExists or AlreadyExists, new Win32Exception(error)); }
            Thread.Sleep(MoveRetryDelay);
        }
        files.AtMovedAside(Path.GetFileName(source));
    }

    [DllImport("kernel32.dll", EntryPoint = "MoveFileExW", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool MoveFileEx(string source, string destination, uint flags);
}

// Nothing was changed: under the locks the store no longer shows the damage the
// user agreed to, or something else stands beside it.
internal sealed class NativeSetAsideRefusedException(NativeStoreAnswer answer)
    : IOException($"The native records were not set aside: {answer.Verdict} {answer.File}, Fan Stop {answer.FanStop}.", answer.Error)
{
    internal NativeStoreAnswer Answer { get; } = answer;
}

// The move was begun and stopped at Entry, which is where it was.
internal sealed class NativeSetAsideStoppedException(string entry, bool inTwoPlaces, Exception? cause = null)
    : IOException(inTwoPlaces ? $"The set-aside folder already holds an entry of this name: {entry}" : $"This record could not be moved: {entry}", cause)
{
    internal string Entry { get; } = entry;
    internal bool InTwoPlaces { get; } = inTwoPlaces;
}
