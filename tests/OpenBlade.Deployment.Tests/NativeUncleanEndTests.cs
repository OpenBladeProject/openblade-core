using OpenBlade.NativeCustody;
using static OpenBlade.Deployment.Tests.NativeHandbackTests;

namespace OpenBlade.Deployment.Tests;

// Every end in native-unclean-ends-v1.json, retired or refused by Setup. A class
// of its own, because xUnit runs one class's cases one after the other and these
// were most of NativeHandbackTests, which then ran alone at the end.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class NativeUncleanEndTests : IDisposable
{
    private readonly SuppliedFixtureStores stores = new();
    public void Dispose() => stores.Dispose();

    [Theory]
    [MemberData(nameof(NativeHandbackTests.EndNames), MemberType = typeof(NativeHandbackTests))]
    public async Task SetupRetiresOrRefusesEachEnd(string name)
    {
        using var ended = await Generation(name);
        await AssertEnd(ended);
    }

    // Setup ends after each record it publishes, and each later run opens the
    // generation as a real run does and goes on from there. The result is that
    // of one run.
    [Theory]
    [MemberData(nameof(NativeHandbackTests.EndsWithAnExit), MemberType = typeof(NativeHandbackTests))]
    public async Task SetupInterruptedAfterEachRecordGoesOn(string name)
    {
        using var ended = await Generation(name);
        string[] attempts = Snapshot(ended.Attempts);
        var published = new List<string>();
        for (int count = 0; ; count++)
        {
            Assert.True(count < 20, name);
            var view = ended.Epochs.RetainFixtureView();
            view.PublishedForTests = path => { published.Add(Path.GetRelativePath(ended.Generation, path)); throw new IOException("interrupted"); };
            var interrupted = await Record.ExceptionAsync(async () =>
            {
                using var selection = (await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, view, default))!;
                // Its launcher refuses the epoch over an exit as over the retirement.
                Assert.Equal(published.Any(path => path == "Retired.bin" || path.StartsWith("attempts", StringComparison.Ordinal)), selection.CanNoLongerStart);
                selection.RetireRecoverableSelection(17, 1, new WindowsNativeHandbackWriter(null));
                Assert.Equal(NativeEpochPhase.Retired, selection.Record.Phase);
            });
            view.Dispose();
            if (interrupted is null) { Assert.Equal(count, published.Count); break; }
            Assert.True(published.Count == count + 1, interrupted.ToString());
        }
        Assert.Equal(ended.Retired(attempts), Snapshot(ended.Attempts));
        // No exit is published twice, and all of them come before the retirement.
        int exits = ended.End.GetProperty("exits").GetArrayLength();
        Assert.Equal(exits, published.Count(path => path.StartsWith("attempts", StringComparison.Ordinal)));
        Assert.Equal(exits, published.Distinct(StringComparer.Ordinal).Count(path => path.StartsWith("attempts", StringComparison.Ordinal)));
        Assert.True(published.IndexOf("Retired.bin") > published.FindLastIndex(path => path.StartsWith("attempts", StringComparison.Ordinal)));
        using var native = ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, ended.Epochs.RetainFixtureView());
        ManagedMailboxRecovery.Resolve(ended.Managed, native, _ => { });
    }
}
