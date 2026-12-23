#if OPENBLADE_NATIVE_PACKAGE_TESTS
using System.Reflection;
using OpenBlade.NativeCustody;

namespace OpenBlade.Setup.Tests;

internal sealed class SetupEndedException(string write) : Exception("Setup ended at " + write);

// Ends one Setup run at the write with this number: that write and every later
// one fails, as when Windows ends the process there. Without a number it only
// lists the writes. Every record, move, deletion and registration is one, and
// so are the folder and the images that a new epoch starts with. The lines that
// Setup adds to its own journal later are in SetupPayloadLeftoversTests.
internal sealed class SetupInterruption(int? endsAt = null)
{
    private const string Unnamed = "a record";
    private readonly List<string> writes = [];

    internal bool Ended { get; private set; }

    // The name of one record, or how it starts, whose write is reported as
    // failed after it was made. Setup goes on, and every other write succeeds.
    internal string? UnconfirmedRecord { get; set; }
    internal IReadOnlyList<string> Writes => writes;
    internal ISetupPayloadFileSystem PayloadFiles => WatchedPayloadFiles.Over(this);

    private void Write(string name)
    {
        if (Ended || writes.Count == endsAt) { Ended = true; throw new SetupEndedException(name); }
        writes.Add(name);
    }

    internal void Watch(WindowsNativeEpochFiles store)
    {
        // The name of a record is known only after it was renamed into place.
        store.RenamingForTests = _ => Write(Unnamed);
        store.PublishedForTests = path =>
        {
            if (writes[^1] == Unnamed) { writes[^1] = Path.GetFileName(Path.GetDirectoryName(path)) == "retirement-proofs" ? "a retirement proof" : Path.GetFileName(path); }
            if (UnconfirmedRecord is { } record && writes[^1].StartsWith(record, StringComparison.Ordinal)) { UnconfirmedRecord = null; throw new IOException("this record may not be written"); }
        };
    }

    internal void Prepare(NativeEpochBoundary reached)
    {
        if (reached is NativeEpochBoundary.Reserved or NativeEpochBoundary.PackageWritten) { Write(reached.ToString()); }
    }

    // The steps of a RehearsedWindows. These three only read.
    internal void Reach(string step)
    {
        if (step is not ("service-exit" or "readiness" or "health")) { Write(step); }
    }

    internal class WatchedPayloadFiles : DispatchProxy
    {
        private readonly WindowsSetupPayloadFileSystem files = new();
        private SetupInterruption interruption = null!;

        internal static ISetupPayloadFileSystem Over(SetupInterruption interruption)
        {
            var proxy = Create<ISetupPayloadFileSystem, WatchedPayloadFiles>();
            ((WatchedPayloadFiles)proxy).interruption = interruption;
            return proxy;
        }

        protected override object? Invoke(MethodInfo? method, object?[]? arguments)
        {
            if (method!.Name is nameof(ISetupPayloadFileSystem.MoveDirectory) or nameof(ISetupPayloadFileSystem.DeleteDirectory)
                or nameof(ISetupPayloadFileSystem.OpenJournal) or nameof(ISetupPayloadFileSystem.DeleteFile))
            { interruption.Write(method.Name); }
            return method.Invoke(files, BindingFlags.DoNotWrapExceptions, null, arguments, null);
        }
    }
}
#endif
