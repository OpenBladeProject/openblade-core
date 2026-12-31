namespace OpenBlade.Setup.Tests;

// Setup's real copy of a payload file. The other tests copy without the wait
// for the disk (UnflushedPayloadFiles), so both must do the same otherwise.
public sealed class SetupPayloadCopyTests : IDisposable
{
    private readonly string root = Directory.CreateTempSubdirectory("ob-payload-copy-").FullName;
    public void Dispose() => Directory.Delete(root, recursive: true);

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void ACopyIsCompleteAndNeverReplacesAFile(bool product)
    {
        ISetupPayloadFileSystem files = product ? new WindowsSetupPayloadFileSystem() : new UnflushedPayloadFiles();
        string source = Path.Combine(root, "source.bin"), destination = Path.Combine(root, "destination.bin");
        // Longer than one copy buffer.
        byte[] bytes = [.. Enumerable.Range(0, 300_000).Select(i => (byte)(i / 251))];
        File.WriteAllBytes(source, bytes);

        files.CopyFile(source, destination);

        Assert.Equal(bytes, File.ReadAllBytes(destination));
        File.WriteAllBytes(destination, [1]);
        Assert.Throws<IOException>(() => files.CopyFile(source, destination));
        Assert.Equal([1], File.ReadAllBytes(destination));
    }
}
