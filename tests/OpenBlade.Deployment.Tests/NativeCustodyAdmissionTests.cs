using System.ComponentModel;
using OpenBlade.NativeCustody;
using static OpenBlade.NativeCustody.NativeCustodyAdmission;

namespace OpenBlade.Deployment.Tests;

// Another process holding a custody lock is contention: admission retries it,
// a fresh attempt admits once the lock is released, and a lock held through
// the bound fails without a fence. Structural refusals fence on first sight.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed partial class ManagedMailboxCorrectionTests
{
    [Theory]
    [InlineData("exclusion")]
    [InlineData("native-writer")]
    public void HeldCustodyLockIsRetriedAndAFreshAttemptAdmitsOnceReleased(string name)
    {
        using var files = Handoff(); using var epochs = Bootstrap();
        IDisposable held = Hold(files, epochs, name);
        var waits = new List<TimeSpan>();
        int attempts = 0;
        using (var startup = Admit(() => { attempts++; return ReleaseAdmission(files, epochs); },
            wait => { waits.Add(wait); if (waits.Count == 2) { held.Dispose(); } }))
        {
            Assert.Equal(3, attempts);
            Assert.Equal(ContentionWaits.Take(2), waits);
            // The admitted startup now owns the exclusion it waited for.
            if (name == "exclusion") { Assert.Equal(Failure.Contention, Classify(Assert.ThrowsAny<IOException>(() => Hold(files, epochs, name)))); }
        }
        Hold(files, epochs, name).Dispose();
    }

    [Theory]
    [InlineData("exclusion")]
    [InlineData("native-writer")]
    public void CustodyLockHeldThroughTheBoundFailsWithoutAFence(string name)
    {
        using var files = Handoff(); using var epochs = Bootstrap();
        var before = Snapshot(files.Root, unlockedOnly: true); var nativeBefore = Snapshot(epochs.Root, unlockedOnly: true);
        var waits = new List<TimeSpan>();
        int attempts = 0;
        NativeCustodyContentionException error;
        using (Hold(files, epochs, name))
        {
            error = Assert.Throws<NativeCustodyContentionException>(
                () => Admit(() => { attempts++; return ReleaseAdmission(files, epochs); }, waits.Add));
        }
        Assert.Equal(ContentionWaits, waits);
        Assert.Equal(waits.Count + 1, attempts);
        Assert.Equal(Failure.Contention, Classify(error.InnerException!));
        Preserved(files.Root, before); Preserved(epochs.Root, nativeBefore);
    }

    [Theory]
    [InlineData("unknown-reservation")]
    [InlineData("root-marker")]
    public void StructuralCustodyFailureFencesOnTheFirstAttempt(string fault)
    {
        using var files = Handoff(); using var epochs = Bootstrap();
        if (fault == "unknown-reservation") { File.WriteAllBytes(Path.Combine(epochs.Root, new string('f', 32) + ".reserved"), []); }
        else { File.WriteAllBytes(Path.Combine(epochs.Root, "root.bin"), "tampered"u8.ToArray()); }
        var waits = new List<TimeSpan>();
        int attempts = 0;
        var fence = Assert.Throws<NativeCustodyFenceException>(
            () => Admit(() => { attempts++; return ReleaseAdmission(files, epochs); }, waits.Add));
        Assert.Equal(1, attempts);
        Assert.Empty(waits);
        Assert.IsAssignableFrom(fault == "root-marker" ? typeof(InvalidDataException) : typeof(IOException), fence.InnerException);
        Assert.Equal(fence.InnerException!.Message, fence.Message);
    }

    [Fact]
    public void ClassificationRetriesOnlySharingAndLockViolations()
    {
        static IOException Open(int code) => new("The native epoch path could not be retained.", new Win32Exception(code));
        Assert.Equal(Failure.Contention, Classify(Open(32)));
        Assert.Equal(Failure.Contention, Classify(Open(33)));
        Assert.Equal(Failure.Contention, Classify(new NativeRecoveryException(NativeRecoveryReason.FirmwareOwnerUnresolved, "owner", Open(32))));
        Assert.Equal(Failure.Contention, Classify(new IOException("sharing", unchecked((int)0x80070020))));
        Assert.Equal(Failure.Contention, Classify(new IOException("lock", unchecked((int)0x80070021))));
        // Access denied cannot be told apart from a DACL refusal, so it fences.
        Assert.Equal(Failure.Fence, Classify(Open(5)));
        Assert.Equal(Failure.Fence, Classify(Open(2)));
        Assert.Equal(Failure.Fence, Classify(new NativeRecoveryException(NativeRecoveryReason.FirmwareOwnerUnresolved, "owner", Open(5))));
        Assert.Equal(Failure.Fence, Classify(new NativeRecoveryException(NativeRecoveryReason.ActiveOrUnknownCustody, "unresolved")));
        Assert.Equal(Failure.Fence, Classify(new NativePackageTrustRefusedException(RefusingNativePackageAuthenticator.Message)));
        Assert.Equal(Failure.Fence, Classify(new InvalidDataException("differs")));
        Assert.Equal(Failure.Fence, Classify(new UnauthorizedAccessException("outside")));
        Assert.Equal(Failure.Unclassified, Classify(new InvalidOperationException("unexpected")));
        Assert.Equal(Failure.Unclassified, Classify(new System.Text.Json.JsonException("unexpected")));
        // A sharing violation wrapped by an unrelated type is still contention.
        Assert.Equal(Failure.Contention, Classify(new InvalidOperationException("wrapped", Open(32))));
    }

    [Fact]
    public void UnclassifiedAdmissionFailureIsRethrownUnchangedWithoutRetry()
    {
        var failure = new InvalidOperationException("unexpected");
        int attempts = 0;
        Assert.Same(failure, Assert.Throws<InvalidOperationException>(
            () => Admit<object>(() => { attempts++; throw failure; }, _ => Assert.Fail("no wait"))));
        Assert.Equal(1, attempts);
    }

    // The release Service admission over private storage: no enrollment, so
    // the unenrolled exclusion resolves the handoff root.
    private static ManagedMailboxStartup.Admission ReleaseAdmission(WindowsNativeEpochFiles files, WindowsNativeEpochFiles epochs) =>
        ManagedMailboxStartup.Open(
            () => ManagedMailboxNativeCustody.AcquireForTests(RefusingNativePackageAuthenticator.Instance, epochs.RetainFixtureView()),
            _ => null, _ => null, native => WindowsManagedMailboxRun.AcquireUnenrolledExclusion(files.RetainFixtureView(), native));

    private static FileStream Hold(WindowsNativeEpochFiles files, WindowsNativeEpochFiles epochs, string name) => name == "exclusion"
        ? files.AcquireServiceCustody(Path.Combine(files.Root, "exclusion.lock"))
        : epochs.AcquireWriter();
}
