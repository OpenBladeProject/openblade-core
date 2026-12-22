using System.Diagnostics;
using OpenBlade.Contracts;

namespace OpenBlade.Setup;

internal enum SetupPayloadLeftoverAction
{
    // No folder of the transaction is needed: delete what is left of it.
    Discard,
    // Nothing is installed: the backup is the previous version. Put it back.
    Restore,
    // A new version nobody confirmed is installed. Keep the backup until one is.
    Keep,
    // No step of a transaction leaves this. Setup touches nothing.
    Refuse,
}

// What earlier Setup runs left in Program Files, decided from each run's own
// journal and the folders that exist, never from a folder's name alone or its
// age. It also holds the journal of the current run.
internal sealed class SetupPayloadLeftovers : IDisposable
{
    private const int MoveAttempts = 25;
    private const int SharingViolation = unchecked((int)0x80070020);
    private static readonly TimeSpan MoveRetryDelay = TimeSpan.FromMilliseconds(100);
    private readonly SetupPaths paths;
    private readonly ISetupPayloadFileSystem files;
    private readonly Action ensureGuardianQuiescent;
    private readonly List<SetupPayloadJournal> kept = [];
    private SetupPayloadJournal? current;

    private SetupPayloadLeftovers(SetupPaths paths, ISetupPayloadFileSystem files, Action ensureGuardianQuiescent)
    { this.paths = paths; this.files = files; this.ensureGuardianQuiescent = ensureGuardianQuiescent; }

    internal string TransactionId => (current ?? throw new ObjectDisposedException(nameof(SetupPayloadLeftovers))).TransactionId;

    // The three folders of one transaction.
    internal static (string Staging, string Backup, string Failed) Folders(SetupPaths paths, string id) =>
        (Path.Combine(paths.ProgramFilesRoot, "OpenBlade.installing." + id), Path.Combine(paths.ProgramFilesRoot, "OpenBlade.rollback." + id),
            Path.Combine(paths.ProgramFilesRoot, "OpenBlade.failed." + id));

    // The complete table. Setup renames the installation to the backup, then
    // staging to the installation. A rollback renames the installation to the
    // failed folder, then the backup to the installation.
    internal static SetupPayloadLeftoverAction Decide(SetupPayloadJournalState journal, bool installed, bool staging, bool backup, bool failed)
    {
        if (!staging && !backup && !failed) { return SetupPayloadLeftoverAction.Discard; }
        return journal switch
        {
            SetupPayloadJournalState.Finished => SetupPayloadLeftoverAction.Discard,
            SetupPayloadJournalState.Superseded when backup && !staging && !failed => SetupPayloadLeftoverAction.Keep,
            SetupPayloadJournalState.Open when !(staging && failed) =>
                !backup ? SetupPayloadLeftoverAction.Discard
                    : !installed ? SetupPayloadLeftoverAction.Restore
                    : staging || failed ? SetupPayloadLeftoverAction.Refuse : SetupPayloadLeftoverAction.Keep,
            _ => SetupPayloadLeftoverAction.Refuse,
        };
    }

    // Resolves every leftover and opens the journal of a new transaction. All
    // refusals come before the first change.
    internal static SetupPayloadLeftovers Begin(SetupPaths paths, ISetupPayloadFileSystem files, Action ensureGuardianQuiescent)
    {
        var leftovers = new SetupPayloadLeftovers(paths, files, ensureGuardianQuiescent);
        var journals = new List<SetupPayloadJournal>();
        try
        {
            foreach (string path in leftovers.Journals()) { journals.Add(leftovers.OpenJournal(path)); }
            if (leftovers.FindUnproven(journals) is { } folder) { throw leftovers.Unproven(folder); }
            var actions = journals.Select(journal => (Journal: journal, Action: leftovers.Decide(journal))).ToArray();
            // Two backups cannot both be the version that was installed.
            if (actions.Count(item => item.Action == SetupPayloadLeftoverAction.Restore) > 1)
            { throw leftovers.Unproven(Folders(paths, actions.First(item => item.Action == SetupPayloadLeftoverAction.Restore).Journal.TransactionId).Backup); }
            foreach (var (journal, action) in actions)
            {
                if (action == SetupPayloadLeftoverAction.Restore) { leftovers.Restore(journal); }
                if (action == SetupPayloadLeftoverAction.Keep)
                {
                    journal.MarkSuperseded();
                    leftovers.kept.Add(journal);
                }
                else { leftovers.Discard(journal); }
            }
            leftovers.current = SetupPayloadJournal.Create(files, paths.ProgramFilesRoot);
            return leftovers;
        }
        catch
        {
            leftovers.Dispose();
            foreach (var journal in journals) { journal.Dispose(); }
            throw;
        }
    }

    // Uninstall removes OpenBlade, so no version has to be kept. It runs before
    // the installation itself is deleted and never fails the uninstall. What it
    // cannot prove or delete is left for the next Setup run.
    internal static void RemoveAll(SetupPaths paths, ISetupPayloadFileSystem files, Action ensureGuardianQuiescent)
    {
        if (!files.DirectoryExists(paths.ProgramFilesRoot)) { return; }
        using var leftovers = new SetupPayloadLeftovers(paths, files, ensureGuardianQuiescent);
        foreach (string path in leftovers.Journals().ToArray())
        {
            try
            {
                using var journal = leftovers.OpenJournal(path);
                if (leftovers.Decide(journal) != SetupPayloadLeftoverAction.Refuse) { leftovers.Discard(journal); }
            }
            catch (Exception failure) { Warn(path, failure); }
        }
    }

    // The new version is installed and confirmed. Durable before the caller deletes
    // the current backup: one cut short by a crash must never be restored.
    internal void MarkCommitted() => (current ?? throw new ObjectDisposedException(nameof(SetupPayloadLeftovers))).MarkFinished();

    internal void DiscardKept()
    {
        foreach (var journal in kept) { Discard(journal); }
        kept.Clear();
    }

    private IEnumerable<string> Journals() => files.EnumerateFiles(paths.ProgramFilesRoot).Where(path => SetupPayloadJournal.ReadTransactionId(path) is not null);

    private SetupPayloadJournal OpenJournal(string path)
    {
        try { return SetupPayloadJournal.Open(files, path); }
        catch (IOException failure) when (failure.HResult == SharingViolation)
        {
            throw new InvalidOperationException("Another OpenBlade Setup is running. Nothing was changed. Wait until it has finished, then run Setup again. "
                + $"If none is running, restart the computer first. (In use: '{path}')", failure);
        }
    }

    // A folder of a transaction that has no journal: older versions of Setup
    // wrote none.
    private string? FindUnproven(List<SetupPayloadJournal> journals)
    {
        foreach (string directory in files.EnumerateDirectories(paths.ProgramFilesRoot))
        {
            string name = Path.GetFileName(Path.TrimEndingDirectorySeparator(directory));
            if (!name.StartsWith("OpenBlade.installing.", StringComparison.OrdinalIgnoreCase)
                && !name.StartsWith("OpenBlade.rollback.", StringComparison.OrdinalIgnoreCase)
                && !name.StartsWith("OpenBlade.failed.", StringComparison.OrdinalIgnoreCase)) { continue; }
            var owner = journals.FirstOrDefault(journal => name.EndsWith("." + journal.TransactionId, StringComparison.OrdinalIgnoreCase));
            if (owner is null || !SetupPaths.IsExactTransactionSiblingDirectory(directory, paths.ProgramFilesRoot)
                || Decide(owner) == SetupPayloadLeftoverAction.Refuse)
            { return directory; }
        }
        return null;
    }

    private InvalidOperationException Unproven(string directory) => new(
        $"Setup cannot tell whether OpenBlade still needs this folder: '{directory}'. Nothing was changed. "
        + "Move it out of Program Files, then run Setup again. Delete it once OpenBlade works.");

    private SetupPayloadLeftoverAction Decide(SetupPayloadJournal journal)
    {
        var (staging, backup, failed) = Folders(paths, journal.TransactionId);
        // Setup creates plain folders only.
        if (new[] { staging, backup, failed }.Any(folder => files.DirectoryExists(folder) && (files.GetAttributes(folder) & FileAttributes.ReparsePoint) != 0))
        { return SetupPayloadLeftoverAction.Refuse; }
        return Decide(journal.State, files.DirectoryExists(paths.InstallDirectory), files.DirectoryExists(staging),
            files.DirectoryExists(backup), files.DirectoryExists(failed));
    }

    // After the rename the folders alone tell that the previous version is back.
    private void Restore(SetupPayloadJournal journal)
    {
        string backup = Folders(paths, journal.TransactionId).Backup;
        for (int attempt = 1; ; attempt++)
        {
            try
            {
                ensureGuardianQuiescent();
                files.MoveDirectory(backup, paths.InstallDirectory);
                Trace.TraceInformation("OpenBlade setup put back the version that an interrupted run had moved to '{0}'.", backup);
                return;
            }
            catch (Exception failure) when (failure is IOException or UnauthorizedAccessException)
            {
                if (attempt < MoveAttempts && !files.DirectoryExists(paths.InstallDirectory)) { Thread.Sleep(MoveRetryDelay); continue; }
                throw new InvalidOperationException($"Setup could not put back the previous version of OpenBlade from '{backup}'. "
                    + "Nothing was deleted. Restart the computer, then run Setup again.", failure);
            }
        }
    }

    // Best effort: a folder that is not needed does not stop Setup. Its journal
    // stays with it, and the next run tries again.
    private void Discard(SetupPayloadJournal journal)
    {
        var (staging, backup, failed) = Folders(paths, journal.TransactionId);
        try
        {
            string[] left = [.. new[] { staging, failed, backup }.Where(files.DirectoryExists)];
            // First, for the same reason as a commit.
            if (left.Length != 0) { journal.MarkFinished(); }
            foreach (string directory in left) { SetupPayloadTransaction.DeleteTransactionDirectory(files, paths, directory, ensureGuardianQuiescent); }
            journal.Delete();
        }
        catch (Exception failure) { Warn(backup, failure); }
        finally { journal.Dispose(); }
    }

    private static void Warn(string path, Exception failure)
    {
        DiagnosticTrace.TraceException(nameof(SetupPayloadLeftovers), nameof(Discard), failure);
        try { Trace.TraceWarning("OpenBlade setup left '{0}' for a later run: {1}", path, failure.Message); }
        catch { /* Logging must not change the result of Setup. */ }
    }

    // The journal goes with the last folder. While one exists it stays, and the
    // next run decides from both.
    public void Dispose()
    {
        foreach (var journal in kept) { journal.Dispose(); }
        kept.Clear();
        if (current is not { } own) { return; }
        current = null;
        var (staging, backup, failed) = Folders(paths, own.TransactionId);
        try { if (!files.DirectoryExists(staging) && !files.DirectoryExists(backup) && !files.DirectoryExists(failed)) { own.Delete(); } }
        catch (Exception failure) { Warn(staging, failure); }
        finally { own.Dispose(); }
    }
}
