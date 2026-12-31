using OpenBlade.NativeCustody;

namespace OpenBlade.Service;

// Setup set damaged native records aside, so nobody knows what native left on
// the laptop. While the hold stands OpenBlade only reads. One stored fact ends
// it for good: the user has applied their settings. A fact that is missing,
// damaged or written for another set-aside means the hold stands.
internal sealed class SetAsideHold
{
    internal const string FileName = "set-aside-released";
    internal const string Message = "OpenBlade set damaged records aside and does not know how this laptop was left. "
        + "It changes nothing until you set the fans to Automatic or apply your settings.";
    private readonly string path;
    private readonly byte[] released;
    private volatile bool stands = true;

    private SetAsideHold(string path, byte[] released)
    {
        this.path = path;
        this.released = released;
    }

    internal bool Stands => stands;

    // Null when the user has released this set-aside before.
    internal static SetAsideHold? Open(NativeSetAsideNote note, string path)
    {
        var hold = new SetAsideHold(path, NativeCanonical.Lines("OpenBlade.NativeSetAsideReleased.v1", note.Id));
        return hold.IsRecorded() ? null : hold;
    }

    // Write-ahead: the caller sends its first change only after this returns. A
    // completed atomic write is the stored end, so nothing is read back: a
    // failed read could only deny an end that the next start will find.
    internal async Task ReleaseAsync()
    {
        await AtomicFile.WriteAsync(path, released, CancellationToken.None).ConfigureAwait(false);
        stands = false;
    }

    private bool IsRecorded()
    {
        try
        {
            using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read);
            if (stream.Length != released.Length) { return false; }
            byte[] actual = new byte[released.Length];
            stream.ReadExactly(actual);
            return actual.AsSpan().SequenceEqual(released);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { return false; }
    }
}
