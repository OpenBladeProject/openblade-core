using System.Text;

namespace OpenBlade.Setup;

internal enum SetupPayloadJournalState
{
    // The transaction may have replaced the installation; its folders tell how far it got.
    Open,
    // A later run found its new version installed and works on that one. The
    // backup is kept until a run commits, and is not restored any more.
    Superseded,
    // None of its folders is needed any more.
    Finished,
    Unreadable,
}

// The durable record of one payload transaction, beside its folders in Program
// Files, where only administrators can write. It exists before the first of
// those folders does and is deleted after the last one, so a folder without it
// was not left by this version of Setup. The file only grows, and a line that a
// power loss cut off does not count. A live Setup holds it open for writing, so
// another run cannot take over its folders. Released installers look at folders
// only and ignore it.
internal sealed class SetupPayloadJournal : IDisposable
{
    private const string Prefix = "OpenBlade.setup.", Suffix = ".journal";
    private const string SupersededLine = "superseded\n", FinishedLine = "finished\n";
    private const int MaximumLength = 256;
    private readonly ISetupPayloadFileSystem files;
    private readonly string path;
    private FileStream? stream;
    private string content;

    private SetupPayloadJournal(ISetupPayloadFileSystem files, string path, string id, FileStream stream, string content)
    {
        this.files = files; this.path = path; this.stream = stream; this.content = content;
        TransactionId = id;
    }

    internal string TransactionId { get; }
    internal SetupPayloadJournalState State => Classify(Header(TransactionId), content);

    internal static SetupPayloadJournal Create(ISetupPayloadFileSystem files, string programFiles)
    {
        string id = Guid.NewGuid().ToString("N");
        string path = Path.Combine(programFiles, Prefix + id + Suffix);
        var journal = new SetupPayloadJournal(files, path, id, files.OpenJournal(path, FileMode.CreateNew), "");
        try { journal.Append(Header(id)); return journal; }
        catch { journal.Dispose(); throw; }
    }

    // The transaction that a file in Program Files is the journal of, or null.
    internal static string? ReadTransactionId(string path)
    {
        string name = Path.GetFileName(path);
        return name.Length == Prefix.Length + 32 + Suffix.Length
            && name.StartsWith(Prefix, StringComparison.OrdinalIgnoreCase) && name.EndsWith(Suffix, StringComparison.OrdinalIgnoreCase)
            && Guid.TryParseExact(name.AsSpan(Prefix.Length, 32), "N", out Guid id) ? id.ToString("N") : null;
    }

    internal static SetupPayloadJournal Open(ISetupPayloadFileSystem files, string path)
    {
        string id = ReadTransactionId(path) ?? throw new ArgumentException("Not a setup journal.", nameof(path));
        FileStream stream = files.OpenJournal(path, FileMode.Open);
        try
        {
            byte[] bytes = new byte[MaximumLength + 1];
            int length = stream.ReadAtLeast(bytes, bytes.Length, throwOnEndOfStream: false);
            // A power loss can leave the file longer than what was written.
            return new(files, path, id, stream, Encoding.ASCII.GetString(bytes, 0, length).TrimEnd('\0'));
        }
        catch { stream.Dispose(); throw; }
    }

    internal static SetupPayloadJournalState Classify(string header, string content)
    {
        if (!content.StartsWith(header, StringComparison.Ordinal)) { return SetupPayloadJournalState.Unreadable; }
        string lines = content[header.Length..];
        if (lines is FinishedLine or SupersededLine + FinishedLine) { return SetupPayloadJournalState.Finished; }
        if (lines.StartsWith(SupersededLine, StringComparison.Ordinal))
        { return IsCutOff(lines[SupersededLine.Length..], FinishedLine) ? SetupPayloadJournalState.Superseded : SetupPayloadJournalState.Unreadable; }
        return IsCutOff(lines, FinishedLine) || IsCutOff(lines, SupersededLine) ? SetupPayloadJournalState.Open : SetupPayloadJournalState.Unreadable;

        static bool IsCutOff(string written, string line) => written.Length < line.Length && line.StartsWith(written, StringComparison.Ordinal);
    }

    internal void MarkSuperseded() { if (State == SetupPayloadJournalState.Open) { Append(SupersededLine); } }
    internal void MarkFinished() { if (State != SetupPayloadJournalState.Finished) { Append(FinishedLine); } }

    // The caller has found that no folder of the transaction is left.
    internal void Delete()
    {
        Dispose();
        files.DeleteFile(path);
    }

    private static string Header(string id) => "OpenBlade.SetupTransaction.v1 " + id + "\n";

    // Durable before it returns: the caller changes folders right after it.
    private void Append(string line)
    {
        FileStream journal = stream ?? throw new ObjectDisposedException(nameof(SetupPayloadJournal));
        string complete = State switch
        {
            SetupPayloadJournalState.Open => Header(TransactionId),
            SetupPayloadJournalState.Superseded => Header(TransactionId) + SupersededLine,
            _ when content.Length == 0 => "",
            _ => throw new InvalidOperationException("Only a readable setup journal can be continued."),
        };
        journal.SetLength(complete.Length);
        journal.Position = complete.Length;
        journal.Write(Encoding.ASCII.GetBytes(line));
        journal.Flush(flushToDisk: true);
        content = complete + line;
    }

    public void Dispose() { stream?.Dispose(); stream = null; }
}
