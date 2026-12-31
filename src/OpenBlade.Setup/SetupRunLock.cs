namespace OpenBlade.Setup;

// One Setup changes this computer at a time. The journal of an install excludes
// only another install, and only while files are staged. An open window of one
// run must not act on what another one installed since.
//
// Only administrators can create the file, and Windows removes it with the
// process.
internal static class SetupRunLock
{
    internal const string FileName = "OpenBlade.setup.lock";

    internal static IDisposable? Take(SetupPaths paths)
    {
        if (!Directory.Exists(paths.ProgramFilesRoot)) { return null; }
        string path = Path.Combine(paths.ProgramFilesRoot, FileName);
        try { return new FileStream(path, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None, bufferSize: 1, FileOptions.DeleteOnClose); }
        catch (IOException failure) when (failure.HResult == SetupPayloadLeftovers.SharingViolation) { throw SetupPayloadLeftovers.AnotherSetup(path, failure); }
        catch (Exception failure) when (failure is IOException or UnauthorizedAccessException) { throw SetupPayloadLeftovers.CannotWrite(failure); }
    }
}
