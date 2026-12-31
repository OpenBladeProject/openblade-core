using OpenBlade.NativeCustody;
using OpenBlade.Testing;
using static OpenBlade.Deployment.Tests.ManagedMailboxCorrectionTests;

namespace OpenBlade.Deployment.Tests;

// A class of its own: its one case writes and reads about 25,000 files, and
// xUnit runs the other cases of its class only before or after it.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class ManagedMailboxRunHistoryTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    [Fact]
    public async Task PrivateFilesystemRunHistoryBeyondFormerCapAdmitsOneNewRunAndFreshSnapshotWithoutTransfers()
    {
        using var files = Handoff(); using var original = await Packages();
        using (files.AcquireWriter()) { }
        var initial = Snapshot(files.Root);
        byte[] projection = original.Managed.VerificationProjection;
        ManagedMailboxRun Seed(int index) => Run() with
        {
            Run = index.ToString("x32", System.Globalization.CultureInfo.InvariantCulture),
            Process = "17:" + (100 + index).ToString(System.Globalization.CultureInfo.InvariantCulture)
        };
        ManagedMailboxBuildBinding Binding(ManagedMailboxRun run) => new(NativeCanonical.Digest(run.Encode()),
            original.Managed.Installation, original.Managed.PackageDigest, original.Managed.EnrollmentDigest);
        using (files.AcquireWriter())
        {
            for (int i = 1; i <= 8193; i++)
            {
                var run = Seed(i); byte[] binding = Binding(run).Encode();
                File.WriteAllBytes(Path.Combine(files.Root, "run-" + run.Run + ".bin"), run.Encode());
                File.WriteAllBytes(Path.Combine(files.Root, "run-binding-" + run.Run + ".bin"), binding);
                File.WriteAllBytes(ManagedMailboxHistory.RunPath(files, run.Run), ManagedMailboxRecovery.RunHistory(run.Encode(), binding, projection));
            }
        }
        Assert.Equal(8193, Directory.EnumerateFiles(files.Root, "mailbox-history-run-*.bin").Count());
        Assert.Empty(Directory.EnumerateFiles(files.Root, "mailbox-history-transfer-*.bin"));
        Assert.Empty(Directory.EnumerateFiles(files.Root, "transfer-*.bin"));
        var next = Seed(8194); var nextBinding = Binding(next);
        using (files.AcquireWriter())
        using (WindowsManagedMailboxRun.StartForTests(files.RetainFixtureView(), next, binding: nextBinding, projection: projection))
        {
            Assert.Throws<IOException>(() => files.AcquireServiceCustody(Path.Combine(files.Root, "exclusion.lock")));
        }
        using (files.AcquireWriter()) { Assert.Null(ManagedMailboxRecovery.Selected(files)); }
        Assert.Equal(8194, Directory.EnumerateFiles(files.Root, "mailbox-history-run-*.bin").Count());
        var expectedNames = initial.Keys.ToHashSet(StringComparer.Ordinal);
        expectedNames.Add("current.bin");
        for (int i = 1; i <= 8194; i++)
        {
            var run = Seed(i); byte[] binding = Binding(run).Encode();
            string runName = "run-" + run.Run + ".bin", bindingName = "run-binding-" + run.Run + ".bin";
            string historyName = Path.GetFileName(ManagedMailboxHistory.RunPath(files, run.Run));
            expectedNames.UnionWith([runName, bindingName, historyName]);
            Assert.Equal(run.Encode(), File.ReadAllBytes(Path.Combine(files.Root, runName)));
            Assert.Equal(binding, File.ReadAllBytes(Path.Combine(files.Root, bindingName)));
            Assert.Equal(ManagedMailboxRecovery.RunHistory(run.Encode(), binding, projection), File.ReadAllBytes(Path.Combine(files.Root, historyName)));
        }
        Assert.Equal(expectedNames.Order(), Directory.EnumerateFileSystemEntries(files.Root).Select(Path.GetFileName).Order());
        // The exact name set is asserted above; the initial files keep their bytes.
        PreservedExisting(files.Root, initial);
        Assert.Equal(next.Encode(), File.ReadAllBytes(Path.Combine(files.Root, "current.bin")));
    }
}
