using System.Runtime.Versioning;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// What the store must have on the disk before it goes on. The other tests leave
// the wait itself out (FixtureDisk).
[SupportedOSPlatform("windows")]
public sealed class NativeStoreDiskTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    private readonly WindowsNativeEpochFiles files = WindowsNativeEpochFiles.CreatePrivateFixture();
    private readonly List<string> flushed = [];

    public void Dispose()
    {
        WindowsNativeEpochFiles.FlushedToDiskForTests.Value = null;
        fixtures.Dispose();
    }

    private string At(string name) => Path.Combine(files.Root, name);

    // Each call must flush the one file that it leaves behind. A file created
    // with its own descriptor has no name to report.
    private string Flushed(Action write)
    {
        flushed.Clear();
        WindowsNativeEpochFiles.FlushedToDiskForTests.Value = flushed.Add;
        write();
        WindowsNativeEpochFiles.FlushedToDiskForTests.Value = null;
        return Assert.Single(flushed);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void EveryFileOfTheStoreIsFlushedOnce(bool waits)
    {
        // Another class of this test host may run beside this one. It only waits longer.
        if (waits) { WindowsNativeEpochFiles.FixturesSkipTheDiskForTests = false; }
        try
        {
            _ = Flushed(() => files.AcquireWriter().Dispose());
            Assert.Equal(At("folder.reserved"), Flushed(() => files.CreateDirectoryOnce(At("folder"))));
            Assert.Equal(At("evidence.bin"), Flushed(() => files.WriteHeldEvidence(At("evidence.bin"), output => output.Write([1, 2])).Dispose()));
            Assert.Equal(files.Staging, Path.GetDirectoryName(Flushed(() => files.Publish(At("record.bin"), [3, 4]))));
            _ = Flushed(() => files.PublishCustody(At("private.bin"), [5, 6]));
        }
        finally { WindowsNativeEpochFiles.FixturesSkipTheDiskForTests = true; }

        Assert.Equal([1, 2], File.ReadAllBytes(At("evidence.bin")));
        Assert.Equal([3, 4], File.ReadAllBytes(At("record.bin")));
        Assert.Equal([5, 6], File.ReadAllBytes(At("private.bin")));
    }

    // Only the oplock tests keep the product's bound. Anything else here fails
    // on it when the disk of a busy computer takes longer for one rename.
    [Fact]
    public void AFixtureWaitsLongerForARenameThanTheProduct()
    {
        Assert.Equal(TimeSpan.FromSeconds(1), WindowsNativeEpochFiles.PublicationOplockWait);
        Assert.Equal(TimeSpan.FromSeconds(30), WindowsNativeEpochFiles.PublicationWait);
    }

    [Fact]
    public void EveryFileOfANewHandoffStoreIsFlushedOnce()
    {
        WindowsNativeEpochFiles.FlushedToDiskForTests.Value = flushed.Add;
        files.CreateOrOpenManagedHandoffChild().Dispose();
        WindowsNativeEpochFiles.FlushedToDiskForTests.Value = null;

        Assert.True(File.Exists(Path.Combine(files.Root, "ManagedHandoff", "exclusion.lock")));
        Assert.Equal(Directory.EnumerateFiles(files.Root, "*", SearchOption.AllDirectories).Count(), flushed.Count);
    }

    [Fact]
    public void ALockThatAnInterruptedOwnerStoreMissesIsFlushed()
    {
        files.Publish(At("root.bin"), NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent"));
        files.EnsureOwnerStore();
        string path = Path.Combine(files.Root, "owner", "writer.lock");
        File.Delete(path);

        _ = Flushed(files.RepairInterruptedOwnerBootstrap);

        Assert.True(File.Exists(path));
    }

    // Only a private fixture may leave the wait out, whatever its host asked for.
    [Fact]
    public void TheProductsStoreAlwaysWaitsForTheDisk()
    {
        Assert.True(WindowsNativeEpochFiles.WaitsForTheDisk(privateFixture: false));
        Assert.True(files.IsPrivateFixture);
    }
}
