namespace OpenBlade.Setup.Tests;

// Setup's own payload file operations without the wait for the disk after each
// copied file. A rehearsed installation copies about forty files into a folder
// that its test deletes again. SetupPayloadCopyTests covers the real copy.
internal sealed class UnflushedPayloadFiles : ISetupPayloadFileSystem
{
    private readonly WindowsSetupPayloadFileSystem inner = new();

    public void CopyFile(string source, string destination)
    {
        using FileStream read = new(source, FileMode.Open, FileAccess.Read, FileShare.Read);
        using FileStream written = new(destination, FileMode.CreateNew, FileAccess.Write, FileShare.None);
        read.CopyTo(written);
    }

    public bool DirectoryExists(string path) => inner.DirectoryExists(path);
    public FileAttributes GetAttributes(string path) => inner.GetAttributes(path);
    public IEnumerable<string> EnumerateFiles(string path) => inner.EnumerateFiles(path);
    public IEnumerable<string> EnumerateDirectories(string path) => inner.EnumerateDirectories(path);
    public void CreateDirectory(string path) => inner.CreateDirectory(path);
    public long GetFileLength(string path) => inner.GetFileLength(path);
    public Stream OpenRead(string path) => inner.OpenRead(path);
    public void MoveDirectory(string source, string destination) => inner.MoveDirectory(source, destination);
    public void DeleteDirectory(string path) => inner.DeleteDirectory(path);
    public FileStream OpenJournal(string path, FileMode mode) => inner.OpenJournal(path, mode);
    public void DeleteFile(string path) => inner.DeleteFile(path);
}
