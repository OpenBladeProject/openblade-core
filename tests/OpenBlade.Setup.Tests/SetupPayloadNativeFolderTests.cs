using System.Diagnostics;
using OpenBlade.Setup;
using TestTree = OpenBlade.Setup.Tests.SetupPayloadTransactionTests.TestTree;

namespace OpenBlade.Setup.Tests;

public sealed class SetupPayloadNativeFolderTests
{
    [Theory]
    [InlineData("native")]
    [InlineData("NATIVE")]
    [InlineData("Native")]
    public async Task FirstInstall_LeavesOutTheNativeFolderInAnyCase(string folder)
    {
        using TestTree tree = new();
        tree.CreateCompletePayload();
        Dictionary<string, string> managed = ReadTree(tree.Payload);
        Write(tree.Payload, folder + @"\openblade-windows-service-candidate.exe", [1]);
        Write(tree.Payload, folder + @"\nested\OpenBlade.Capture.exe", [2]);
        Dictionary<string, string> bundle = ReadTree(tree.Payload);
        RecordingPayloadFileSystem files = new();
        RecordingSetupProgressReporter progress = new();

        await using ISetupPayloadTransaction transaction =
            await tree.CreatePlatform(files, progress).StagePayloadAsync(CancellationToken.None);
        await transaction.ActivateAsync(CancellationToken.None);
        await transaction.CommitAsync(CancellationToken.None);

        Assert.Equal(managed, ReadTree(tree.Install));
        Assert.False(Directory.Exists(Path.Combine(tree.Install, folder)));
        Assert.DoesNotContain(files.Read, path => IsUnder(path, Path.Combine(tree.Payload, folder)));
        Assert.DoesNotContain(progress.Events.SelectMany(report => report.Arguments), argument =>
            argument.StartsWith(folder, StringComparison.OrdinalIgnoreCase));
        Assert.Equal(bundle, ReadTree(tree.Payload));
    }

    [Fact]
    public async Task OnlyTheTopLevelFolderIsLeftOut()
    {
        using TestTree tree = new();
        tree.CreateCompletePayload();
        Write(tree.Payload, @"licenses\native\notice.txt", [1]);
        Write(tree.Payload, @"native-notices\notice.txt", [2]);
        Dictionary<string, string> expected = ReadTree(tree.Payload);

        await InstallAsync(tree);

        Assert.Equal(expected, ReadTree(tree.Install));
    }

    [Fact]
    public async Task StagedNativeFolder_IsNotAcceptedAsPartOfThePayload()
    {
        using TestTree tree = new();
        tree.CreateCompletePayload();
        tree.WriteInstall("old.txt", [1]);
        bool added = false;
        RecordingPayloadFileSystem files = new()
        {
            AfterCopy = destination =>
            {
                if (!added)
                {
                    added = true;
                    string staging = Assert.Single(
                        Directory.GetDirectories(tree.ProgramFiles, "OpenBlade.installing.*"));
                    Write(staging, @"native\planted.exe", [1]);
                }
            },
        };

        await Assert.ThrowsAsync<InvalidDataException>(() =>
            tree.CreatePlatform(files).StagePayloadAsync(CancellationToken.None));

        Assert.Empty(Directory.GetDirectories(tree.ProgramFiles, "OpenBlade.installing.*"));
        Assert.True(File.Exists(Path.Combine(tree.Install, "old.txt")));
    }

    [Fact]
    public async Task LinkInsideTheNativeFolder_IsNotFollowed()
    {
        using TestTree tree = new();
        tree.CreateCompletePayload();
        Dictionary<string, string> managed = ReadTree(tree.Payload);
        string outside = Path.Combine(tree.Root, "outside");
        Write(outside, "secret.bin", [1]);
        string link = Path.Combine(tree.Payload, "native", "linked");
        Directory.CreateDirectory(Path.GetDirectoryName(link)!);
        await CreateJunctionAsync(link, outside);
        try
        {
            await InstallAsync(tree);

            Assert.Equal(managed, ReadTree(tree.Install));
            Assert.True(File.Exists(Path.Combine(outside, "secret.bin")));
        }
        finally
        {
            Directory.Delete(link);
        }
    }

    [Fact]
    public async Task NativeFolderThatIsItselfALink_IsRefused()
    {
        using TestTree tree = new();
        tree.CreateCompletePayload();
        string outside = Path.Combine(tree.Root, "outside");
        Write(outside, "secret.bin", [1]);
        string link = Path.Combine(tree.Payload, "native");
        await CreateJunctionAsync(link, outside);
        try
        {
            InvalidDataException failure = await Assert.ThrowsAsync<InvalidDataException>(() =>
                tree.CreatePlatform().StagePayloadAsync(CancellationToken.None));

            Assert.Contains("reparse", failure.Message, StringComparison.OrdinalIgnoreCase);
            Assert.Empty(Directory.GetDirectories(tree.ProgramFiles));
        }
        finally
        {
            Directory.Delete(link);
        }
    }

    [Fact]
    public async Task RepairOverAnEarlierCopy_RemovesTheInstalledNativeFolder()
    {
        using TestTree tree = new();
        tree.CreateCompletePayload();
        Dictionary<string, string> managed = ReadTree(tree.Payload);
        Write(tree.Payload, @"native\new.exe", [1]);
        tree.WriteInstall(@"native\old.exe", [2]);

        await InstallAsync(tree);

        Assert.Equal(managed, ReadTree(tree.Install));
        Assert.False(Directory.Exists(Path.Combine(tree.Install, "native")));
        Assert.Empty(Directory.GetDirectories(tree.ProgramFiles, "OpenBlade.rollback.*"));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task Rollback_RestoresThePreviousTreeAndNothingFromTheBundle(bool previousInstall)
    {
        using TestTree tree = new();
        tree.CreateCompletePayload();
        Write(tree.Payload, @"native\new.exe", [1]);
        if (previousInstall)
        {
            tree.WriteInstall("old.txt", [2]);
            tree.WriteInstall(@"native\old.exe", [3]);
        }
        Dictionary<string, string>? before = previousInstall ? ReadTree(tree.Install) : null;

        await using ISetupPayloadTransaction transaction =
            await tree.CreatePlatform().StagePayloadAsync(CancellationToken.None);
        await transaction.ActivateAsync(CancellationToken.None);
        Assert.False(Directory.Exists(Path.Combine(tree.Install, "native")));
        await transaction.RollbackAsync(CancellationToken.None);

        Assert.Equal(previousInstall, Directory.Exists(tree.Install));
        if (before is not null)
        {
            Assert.Equal(before, ReadTree(tree.Install));
        }
        Assert.True(File.Exists(Path.Combine(tree.Payload, "native", "new.exe")));
        Assert.Equal(previousInstall ? [tree.Install] : [], Directory.GetDirectories(tree.ProgramFiles));
    }

    [Fact]
    public async Task Uninstall_RemovesAnEarlierInstalledNativeFolderAndKeepsTheBundle()
    {
        using TestTree tree = new();
        tree.CreateCompletePayload();
        Write(tree.Payload, @"native\new.exe", [1]);
        await InstallAsync(tree);
        tree.WriteInstall(@"native\old.exe", [2]);
        Dictionary<string, string> bundle = ReadTree(tree.Payload);

        await tree.CreatePlatform(guardianGuard: new ClearGuardianGuard())
            .RemoveBinariesAsync(CancellationToken.None);

        Assert.False(Directory.Exists(tree.Install));
        Assert.Equal(bundle, ReadTree(tree.Payload));
    }

    private static async Task InstallAsync(TestTree tree)
    {
        await using ISetupPayloadTransaction transaction =
            await tree.CreatePlatform().StagePayloadAsync(CancellationToken.None);
        await transaction.ActivateAsync(CancellationToken.None);
        await transaction.CommitAsync(CancellationToken.None);
    }

    private static Dictionary<string, string> ReadTree(string root) =>
        Directory.EnumerateFiles(root, "*", SearchOption.AllDirectories).ToDictionary(
            path => Path.GetRelativePath(root, path),
            path => Convert.ToHexString(File.ReadAllBytes(path)));

    private static bool IsUnder(string path, string directory) =>
        path.Equals(directory, StringComparison.OrdinalIgnoreCase)
        || path.StartsWith(directory + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase);

    private static void Write(string root, string relativePath, byte[] bytes)
    {
        string path = Path.Combine(root, relativePath);
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        File.WriteAllBytes(path, bytes);
    }

    private static async Task CreateJunctionAsync(string link, string target)
    {
        ProcessStartInfo startInfo = new(Path.Combine(Environment.SystemDirectory, "cmd.exe"))
        {
            CreateNoWindow = true,
            UseShellExecute = false,
        };
        foreach (string argument in new[] { "/c", "mklink", "/J", link, target })
        {
            startInfo.ArgumentList.Add(argument);
        }
        using Process process = Process.Start(startInfo)!;
        await process.WaitForExitAsync();
        Assert.Equal(0, process.ExitCode);
    }

    private sealed class ClearGuardianGuard : ISetupGuardianQuiescenceGuard
    {
        public void EnsureClear()
        {
        }

        public void EnsureNoFanOwner()
        {
        }

        public void EnsureNoForeignReservation(int? serviceProcessId)
        {
        }
    }

    // Records every path Setup looks at, to show which ones it never touched.
    private sealed class RecordingPayloadFileSystem : ISetupPayloadFileSystem
    {
        private readonly WindowsSetupPayloadFileSystem inner = new();

        public List<string> Read { get; } = [];
        public Action<string>? AfterCopy { get; init; }

        public bool DirectoryExists(string path) => inner.DirectoryExists(path);
        public FileAttributes GetAttributes(string path) => inner.GetAttributes(path);
        public IEnumerable<string> EnumerateFiles(string path) => inner.EnumerateFiles(Record(path));
        public IEnumerable<string> EnumerateDirectories(string path) => inner.EnumerateDirectories(Record(path));
        public void CreateDirectory(string path) => inner.CreateDirectory(path);
        public long GetFileLength(string path) => inner.GetFileLength(Record(path));
        public Stream OpenRead(string path) => inner.OpenRead(Record(path));
        public void MoveDirectory(string source, string destination) => inner.MoveDirectory(source, destination);
        public void DeleteDirectory(string path) => inner.DeleteDirectory(path);
        public FileStream OpenJournal(string path, FileMode mode) => inner.OpenJournal(path, mode);
        public void DeleteFile(string path) => inner.DeleteFile(path);

        public void CopyFile(string source, string destination)
        {
            inner.CopyFile(Record(source), destination);
            AfterCopy?.Invoke(destination);
        }

        private string Record(string path)
        {
            Read.Add(path);
            return path;
        }
    }
}
