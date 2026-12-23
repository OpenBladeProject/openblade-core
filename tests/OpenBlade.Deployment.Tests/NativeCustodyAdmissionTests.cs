using System.ComponentModel;
using OpenBlade.NativeCustody;
using Failure = OpenBlade.NativeCustody.NativeCustodyAdmission.Failure;

using OpenBlade.Testing;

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
        using (var startup = ReleaseAdmit(() => { attempts++; return ReleaseAdmission(files, epochs); },
            wait => { waits.Add(wait); if (waits.Count == 2) { held.Dispose(); } }))
        {
            Assert.Equal(3, attempts);
            Assert.Equal(NativeCustodyAdmission.ContentionWaits.Take(2), waits);
            // The admitted startup now owns the exclusion it waited for.
            if (name == "exclusion") { Assert.Equal(Failure.Contention, ReleaseClassify(Assert.ThrowsAny<IOException>(() => Hold(files, epochs, name)))); }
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
                () => ReleaseAdmit(() => { attempts++; return ReleaseAdmission(files, epochs); }, waits.Add));
        }
        Assert.Equal(NativeCustodyAdmission.ContentionWaits, waits);
        Assert.Equal(waits.Count + 1, attempts);
        Assert.Equal(Failure.Contention, ReleaseClassify(error.InnerException!));
        // The reason names the held path and its Win32 error.
        Assert.Contains(name == "exclusion" ? "exclusion.lock" : "writer.lock", error.Message, StringComparison.Ordinal);
        Assert.EndsWith("(Win32 error 32)", error.Message, StringComparison.Ordinal);
        Preserved(files.Root, before, unlockedOnly: true); Preserved(epochs.Root, nativeBefore, unlockedOnly: true);
    }

    [Theory]
    [InlineData("unknown-reservation")]
    [InlineData("root-marker")]
    [InlineData("malformed-base64")]
    public void StructuralCustodyFailureFencesOnTheFirstAttempt(string fault)
    {
        using var files = Handoff(); using var epochs = Bootstrap();
        switch (fault)
        {
            case "unknown-reservation": File.WriteAllBytes(Path.Combine(epochs.Root, new string('f', 32) + ".reserved"), []); break;
            case "root-marker": File.WriteAllBytes(Path.Combine(epochs.Root, "root.bin"), "tampered"u8.ToArray()); break;
            // A retained transfer whose run and request fields are not base64.
            default:
                files.Publish(Path.Combine(files.Root, "transfer-00000000000000000001.bin"),
                    NativeCanonical.Lines("OpenBlade.ManagedMailboxTransfer.v2", "1", new string('0', 64), "!not-base64!", "!not-base64!"));
                break;
        }
        var before = Snapshot(files.Root, unlockedOnly: true);
        var waits = new List<TimeSpan>();
        int attempts = 0;
        var fence = Assert.Throws<NativeCustodyFenceException>(
            () => ReleaseAdmit(() => { attempts++; return ReleaseAdmission(files, epochs); }, waits.Add));
        Assert.Equal(1, attempts);
        Assert.Empty(waits);
        Assert.IsAssignableFrom(fault == "unknown-reservation" ? typeof(IOException) : typeof(InvalidDataException), fence.InnerException);
        Assert.Equal(fence.InnerException!.Message, fence.Message);
        if (fault == "malformed-base64")
        {
            Assert.Equal("OpenBlade.ManagedMailboxTransfer.v2 carries a malformed base64 field.", fence.Message);
            Assert.IsType<FormatException>(fence.InnerException.InnerException);
        }
        Preserved(files.Root, before, unlockedOnly: true);
    }

    [Fact]
    public void ClassificationRetriesOnlySharingAndLockViolations()
    {
        static IOException Open(int code) => new("The native epoch path could not be retained.", new Win32Exception(code));
        Assert.Equal(Failure.Contention, ReleaseClassify(Open(32)));
        Assert.Equal(Failure.Contention, ReleaseClassify(Open(33)));
        Assert.Equal(Failure.Contention, ReleaseClassify(new NativeRecoveryException(NativeRecoveryReason.FirmwareOwnerUnresolved, "owner", Open(32))));
        Assert.Equal(Failure.Contention, ReleaseClassify(new IOException("sharing", unchecked((int)0x80070020))));
        Assert.Equal(Failure.Contention, ReleaseClassify(new IOException("lock", unchecked((int)0x80070021))));
        // Access denied cannot be told apart from a DACL refusal, so it fences.
        Assert.Equal(Failure.Fence, ReleaseClassify(Open(5)));
        Assert.Equal(Failure.Fence, ReleaseClassify(Open(2)));
        Assert.Equal(Failure.Fence, ReleaseClassify(new NativeRecoveryException(NativeRecoveryReason.FirmwareOwnerUnresolved, "owner", Open(5))));
        Assert.Equal(Failure.Fence, ReleaseClassify(new NativeRecoveryException(NativeRecoveryReason.ActiveOrUnknownCustody, "unresolved")));
        Assert.Equal(Failure.Fence, ReleaseClassify(new NativePackageTrustRefusedException(RefusingNativePackageAuthenticator.Message)));
        Assert.Equal(Failure.Fence, ReleaseClassify(new InvalidDataException("differs")));
        Assert.Equal(Failure.Fence, ReleaseClassify(new UnauthorizedAccessException("outside")));
        // Record parsing converts its FormatException; a raw one is not a custody refusal.
        Assert.Equal(Failure.Fence, ReleaseClassify(Assert.Throws<InvalidDataException>(() => NativeCanonical.Base64("!", "record"))));
        Assert.Equal(Failure.Unclassified, ReleaseClassify(new FormatException("unexpected")));
        Assert.Equal(Failure.Unclassified, ReleaseClassify(new InvalidOperationException("unexpected")));
        Assert.Equal(Failure.Unclassified, ReleaseClassify(new System.Text.Json.JsonException("unexpected")));
        // A sharing violation wrapped by an unrelated type is still contention.
        Assert.Equal(Failure.Contention, ReleaseClassify(new InvalidOperationException("wrapped", Open(32))));
    }

    // The trust domain's own authentication failure fences under that domain
    // only; the release authenticator authenticates nothing and knows none.
    [Fact]
    public void TrustDomainAuthenticationFailureFencesUnderItsOwnTrust()
    {
        var failure = new OpenBladeReleaseVerificationException(OpenBladeReleaseVerificationFailure.PolicyInvalid, "signature differs");
        Assert.Equal(Failure.Fence, NativeCustodyAdmission.Classify(failure, LocalDevNativePackageTrust.Default));
        Assert.Equal(Failure.Unclassified, ReleaseClassify(failure));
        int attempts = 0;
        var fence = Assert.Throws<NativeCustodyFenceException>(() => NativeCustodyAdmission.Admit<object>(
            () => { attempts++; throw failure; }, LocalDevNativePackageTrust.Default, _ => Assert.Fail("no wait")));
        Assert.Same(failure, fence.InnerException);
        Assert.Equal(1, attempts);
    }

    // A held path below a wrapping custody refusal stays in the reason.
    [Fact]
    public void ContentionDetailKeepsTheWrappedHeldPath()
    {
        var held = new IOException("The native epoch path could not be retained: C:\\custody\\owner\\writer.lock", new Win32Exception(32));
        var wrapped = new NativeRecoveryException(NativeRecoveryReason.FirmwareOwnerUnresolved, "Native firmware owner is unresolved.", held);
        Assert.Equal(Failure.Contention, ReleaseClassify(wrapped));
        Assert.EndsWith(" Caused by: The native epoch path could not be retained: C:\\custody\\owner\\writer.lock (Win32 error 32)",
            new NativeCustodyContentionException(wrapped).Message, StringComparison.Ordinal);
    }

    // An old terminal must re-read the current LocalDev enrollment; a malformed
    // one is invalid custody data, so admission fences on the first attempt.
    [Theory]
    [InlineData("truncated", typeof(System.Text.Json.JsonException))]
    [InlineData("array", typeof(InvalidOperationException))]
    [InlineData("string-schema", typeof(InvalidOperationException))]
    [InlineData("overflowing-schema", typeof(FormatException))]
    public async Task MalformedLocalDevEnrollmentFencesUnderLocalDevTrust(string fault, Type parseFailure)
    {
        using var files = Handoff(); using var epochs = Bootstrap(); using var original = await Packages('d');
        using var transfer = SignedTransfer(files, original, Run(), '6');
        var selected = ManagedMailboxRecovery.Selected(files)!;
        using (var native = ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView()))
        using (var exclusion = files.AcquireServiceCustody(Path.Combine(files.Root, "exclusion.lock")))
        { ManagedMailboxRecovery.Resolve(files, native); }
        // Old-format terminal without its run or transfer projection.
        File.Delete(ManagedMailboxHistory.RunPath(files, Run().Run));
        File.Delete(ManagedMailboxRecovery.PathFor(files, selected, "history"));
        const string fields = "\"installationId\":\"x\",\"enrolledAccountSid\":\"x\",\"deploymentPolicyId\":\"x\",\"brokerVersion\":\"x\","
            + "\"developmentSigningKeyId\":\"x\",\"developmentSigningSubjectPublicKeyInfoBase64\":\"x\",\"enrolledAt\":\"x\"";
        string enrollment = fault switch
        {
            "truncated" => "{\"schemaVersion\":1,",
            "array" => "[]",
            "string-schema" => "{\"schemaVersion\":\"1\"," + fields + "}",
            _ => "{\"schemaVersion\":1e99," + fields + "}",
        };
        using var source = WindowsNativeEpochFiles.CreatePrivateFixture();
        string path = Path.Combine(source.Root, "enrollment.json");
        File.WriteAllBytes(path, System.Text.Encoding.UTF8.GetBytes(enrollment));
        int reads = 0;
        var trust = new LocalDevNativePackageTrust(() =>
        {
            reads++;
            using var held = source.OpenFile(path);
            return NativeLocalDevEnrollment.FromHeld(held);
        });
        var before = Snapshot(files.Root, unlockedOnly: true);
        var fence = Assert.Throws<NativeCustodyFenceException>(() => NativeCustodyAdmission.Admit(
            () => ManagedMailboxStartup.Open(
                () => ManagedMailboxNativeCustody.AcquireForTests(trust, epochs.RetainFixtureView()),
                _ => null, _ => null, native => WindowsManagedMailboxRun.AcquireUnenrolledExclusion(files.RetainFixtureView(), native)),
            trust, _ => Assert.Fail("no wait")));
        Assert.Equal(1, reads);
        var refusal = Assert.IsType<InvalidDataException>(fence.InnerException);
        Assert.Equal("Native LocalDev enrollment is malformed.", refusal.Message);
        Assert.IsAssignableFrom(parseFailure, refusal.InnerException);
        Preserved(files.Root, before, unlockedOnly: true);
    }

    [Fact]
    public void UnclassifiedAdmissionFailureIsRethrownUnchangedWithoutRetry()
    {
        var failure = new InvalidOperationException("unexpected");
        int attempts = 0;
        Assert.Same(failure, Assert.Throws<InvalidOperationException>(
            () => ReleaseAdmit<object>(() => { attempts++; throw failure; }, _ => Assert.Fail("no wait"))));
        Assert.Equal(1, attempts);
    }

    // Optional storage that another process holds is contention, not absent
    // storage: admission retries it and admits once it is released.
    [Theory]
    [InlineData("managed")]
    [InlineData("legacy")]
    public void HeldOptionalStorageIsRetriedAndAFreshAttemptAdmitsOnceReleased(string name)
    {
        using var files = Handoff(); using var epochs = Bootstrap(); using var store = HeldOptionalStore.Create(name, files);
        IDisposable held = store.Hold();
        var waits = new List<TimeSpan>();
        int attempts = 0;
        using (var startup = ReleaseAdmit(() => { attempts++; return OptionalAdmission(epochs, store.Storage); },
            wait => { waits.Add(wait); if (waits.Count == 2) { held.Dispose(); } }))
        {
            Assert.Equal(3, attempts);
            Assert.Equal(NativeCustodyAdmission.ContentionWaits.Take(2), waits);
            // The admitted startup owns the optional store's exclusion.
            Assert.Equal(Failure.Contention, ReleaseClassify(Assert.ThrowsAny<IOException>(() => store.AcquireExclusion())));
        }
        store.AcquireExclusion().Dispose();
    }

    [Theory]
    [InlineData("managed")]
    [InlineData("legacy")]
    public void OptionalStorageHeldThroughTheBoundFailsWithoutAFence(string name)
    {
        using var files = Handoff(); using var epochs = Bootstrap(); using var store = HeldOptionalStore.Create(name, files);
        var before = Snapshot(store.Root, unlockedOnly: true);
        var waits = new List<TimeSpan>();
        int attempts = 0;
        NativeCustodyContentionException error;
        using (store.Hold())
        {
            error = Assert.Throws<NativeCustodyContentionException>(
                () => ReleaseAdmit(() => { attempts++; return OptionalAdmission(epochs, store.Storage); }, waits.Add));
        }
        Assert.Equal(NativeCustodyAdmission.ContentionWaits, waits);
        Assert.Equal(waits.Count + 1, attempts);
        Assert.Contains(store.HeldPath, error.Message, StringComparison.Ordinal);
        Assert.EndsWith("(Win32 error 32)", error.Message, StringComparison.Ordinal);
        // Nothing was created or adopted in the held store.
        Preserved(store.Root, before, unlockedOnly: true);
    }

    // A missing or untrusted optional store is still unavailable storage:
    // admission proceeds on its first attempt without it and creates nothing.
    [Theory]
    [InlineData("managed", "missing")]
    [InlineData("managed", "untrusted")]
    [InlineData("legacy", "missing")]
    [InlineData("legacy", "untrusted")]
    public void MissingOrUntrustedOptionalStorageStaysOptional(string name, string fault)
    {
        using var files = Handoff(); using var epochs = Bootstrap(); using var scratch = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = Path.Combine(scratch.Root, fault);
        // Owned by the token user, so it is not a protected root.
        if (fault == "untrusted") { Directory.CreateDirectory(root); }
        var refusal = Assert.ThrowsAny<Exception>(() => WindowsNativeEpochFiles.OpenProtected(root).Dispose());
        if (fault == "missing")
        { Assert.Contains(Assert.IsType<Win32Exception>(Assert.IsType<IOException>(refusal).InnerException).NativeErrorCode, new[] { 2, 3 }); }
        else { Assert.IsType<UnauthorizedAccessException>(refusal); }
        AdmitsOnceWithoutOptionalStorage(name, epochs, files, ProductShapedStorage(name, root, files));
        Assert.Equal(fault == "untrusted", Directory.Exists(root));
        if (fault == "untrusted") { Assert.Empty(Directory.EnumerateFileSystemEntries(root)); }
    }

    // Any user may create the legacy root, or the anchor before Setup does, in
    // ProgramData and keep it open. Holding an entry it owns must not let an
    // untrusted owner turn its refusal into retried contention.
    [Theory]
    [InlineData("managed", "delete")]
    [InlineData("managed", "share-none")]
    [InlineData("legacy", "delete")]
    [InlineData("legacy", "share-none")]
    public void UntrustedOptionalStorageHeldByItsOwnerStaysOptional(string name, string mode)
    {
        using var files = Handoff(); using var epochs = Bootstrap(); using var scratch = WindowsNativeEpochFiles.CreatePrivateFixture();
        // Owned by the token user, so it is not a protected root.
        string root = Path.Combine(scratch.Root, "squatted");
        Directory.CreateDirectory(root);
        using (HoldDirectory(root, mode))
        {
            // The held root refuses as untrusted, not as a sharing violation.
            var refusal = Assert.IsType<UnauthorizedAccessException>(Record.Exception(() => WindowsNativeEpochFiles.OpenProtected(root).Dispose()));
            Assert.Equal("The held native epoch path is untrusted: " + root, refusal.Message);
            Assert.Equal(Failure.Fence, ReleaseClassify(refusal));
            AdmitsOnceWithoutOptionalStorage(name, epochs, files, ProductShapedStorage(name, root, files));
        }
        Assert.Empty(Directory.EnumerateFileSystemEntries(root));
    }

    // Required custody uses the same open: a held native writer lock whose
    // descriptor the scope rejects fences on the first attempt, as it does
    // when nobody holds it, instead of being retried as contention.
    [Fact]
    public void UntrustedHeldNativeWriterLockFencesInsteadOfRetrying()
    {
        using var files = Handoff(); using var epochs = Bootstrap();
        epochs.AcquireWriter().Dispose();
        var writer = new FileInfo(Path.Combine(epochs.Root, "writer.lock"));
        var security = writer.GetAccessControl();
        security.AddAccessRule(new System.Security.AccessControl.FileSystemAccessRule(
            new System.Security.Principal.SecurityIdentifier(System.Security.Principal.WellKnownSidType.BuiltinUsersSid, null),
            System.Security.AccessControl.FileSystemRights.Read, System.Security.AccessControl.AccessControlType.Allow));
        writer.SetAccessControl(security);
        Assert.IsType<UnauthorizedAccessException>(Record.Exception(() => epochs.AcquireWriter().Dispose()));
        var waits = new List<TimeSpan>();
        int attempts = 0;
        NativeCustodyFenceException fence;
        using (HoldFile(writer.FullName))
        {
            fence = Assert.Throws<NativeCustodyFenceException>(
                () => ReleaseAdmit(() => { attempts++; return ReleaseAdmission(files, epochs); }, waits.Add));
        }
        Assert.IsType<UnauthorizedAccessException>(fence.InnerException);
        // The reason names the held path.
        Assert.Equal("The held native epoch path is untrusted: " + writer.FullName, fence.Message);
        Assert.Equal(1, attempts);
        Assert.Empty(waits);
    }

    // A squatted junction to a trusted directory: the probe reads the
    // junction's own descriptor, never its target's, or a trusted target would
    // turn the squat back into retried contention.
    [Theory]
    [InlineData("delete")]
    [InlineData("share-none")]
    public void HeldJunctionSquatStaysOptional(string mode)
    {
        using var files = Handoff(); using var epochs = Bootstrap(); using var scratch = WindowsNativeEpochFiles.CreatePrivateFixture();
        string target = Environment.GetFolderPath(Environment.SpecialFolder.Windows);
        // The target alone passes a protected root's owner and DACL check.
        WindowsNativeEpochFiles.OpenProtected(target).Dispose();
        string junction = Path.Combine(scratch.Root, "junction");
        CreateJunction(junction, target);
        try
        {
            using (HoldDirectory(junction, mode))
            {
                Assert.IsType<UnauthorizedAccessException>(Record.Exception(() => WindowsNativeEpochFiles.OpenProtected(junction).Dispose()));
                AdmitsOnceWithoutOptionalStorage("managed", epochs, files, ProductShapedStorage("managed", junction, files));
            }
        }
        finally { Directory.Delete(junction); }
    }

    // A held handoff exclusion with an ordinary inherited DACL is a public
    // lock, which private custody never adopts: it fences on the first
    // attempt, as it does unheld, and is never retried.
    [Fact]
    public void HeldPublicExclusionLockFencesOnFirstAttempt()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture(); using var epochs = Bootstrap();
        string exclusion = Path.Combine(files.Root, "exclusion.lock");
        File.WriteAllBytes(exclusion, []);
        Assert.IsType<UnauthorizedAccessException>(Record.Exception(() => files.AcquireServiceCustody(exclusion).Dispose()));
        var waits = new List<TimeSpan>();
        int attempts = 0;
        NativeCustodyFenceException fence;
        using (HoldFile(exclusion))
        {
            fence = Assert.Throws<NativeCustodyFenceException>(
                () => ReleaseAdmit(() => { attempts++; return ReleaseAdmission(files, epochs); }, waits.Add));
        }
        Assert.Equal("The held native epoch path is untrusted: " + exclusion, fence.Message);
        Assert.Equal(1, attempts);
        Assert.Empty(waits);
    }

    // Authenticated legacy cleanup also accepts a legacy public lock's DACL,
    // so the same held lock is contention for that open and untrusted for the
    // private-custody open.
    [Fact]
    public void HeldLegacyCleanupLockIsContentionOnlyForTheLegacyCleanupOpen()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string path = Path.Combine(files.Root, "legacy-custody.lock");
        File.WriteAllBytes(path, []);
        files.AcquireServiceCustody(path, authenticatedLegacyCleanup: true).Dispose();
        using (HoldFile(path))
        {
            Assert.Equal(Failure.Contention, ReleaseClassify(
                Assert.ThrowsAny<IOException>(() => files.AcquireServiceCustody(path, authenticatedLegacyCleanup: true))));
            var refusal = Assert.IsType<UnauthorizedAccessException>(Record.Exception(() => files.AcquireServiceCustody(path)));
            Assert.Equal("The held native epoch path is untrusted: " + path, refusal.Message);
        }
    }

    internal static void CreateJunction(string junction, string target)
    {
        using var mklink = System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo("cmd.exe")
        {
            ArgumentList = { "/d", "/c", "mklink", "/J", junction, target },
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardOutput = true,
        })!;
        mklink.StandardOutput.ReadToEnd();
        mklink.WaitForExit();
        Assert.Equal(0, mklink.ExitCode);
        Assert.True(File.GetAttributes(junction).HasFlag(FileAttributes.ReparsePoint));
    }

    // Only the listed refusals mean unavailable storage. Any other failure of
    // an optional store's open is not adopted as absence: admission stops with
    // it unchanged, on the first attempt, and leaves no exclusion behind.
    [Theory]
    [InlineData("managed", "invalid-operation")]
    [InlineData("managed", "cryptographic")]
    [InlineData("legacy", "invalid-operation")]
    [InlineData("legacy", "cryptographic")]
    public void UnlistedOptionalStorageFailureIsNotTakenAsAbsence(string name, string kind)
    {
        using var files = Handoff(); using var epochs = Bootstrap();
        Exception failure = kind == "cryptographic"
            ? new System.Security.Cryptography.CryptographicException("unexpected")
            : new InvalidOperationException("unexpected");
        var storage = name == "managed"
            ? new ManagedMailboxStorage(() => false, () => throw new InvalidOperationException("No legacy root"), () => throw failure)
            : new ManagedMailboxStorage(() => true, () => throw failure, () => files.RetainFixtureView());
        int attempts = 0;
        Assert.Same(failure, Record.Exception(
            () => ReleaseAdmit(() => { attempts++; return OptionalAdmission(epochs, storage); }, _ => Assert.Fail("no wait"))));
        Assert.Equal(1, attempts);
        files.AcquireServiceCustody(Path.Combine(files.Root, "exclusion.lock")).Dispose();
    }

    // Optional storage at an unprotected root, opened as the product opens it:
    // a protected anchor and its handoff child, or a protected legacy root
    // observed present (a missing one went away after that check).
    private static ManagedMailboxStorage ProductShapedStorage(string name, string root, WindowsNativeEpochFiles managed) => name == "managed"
        ? new(() => false, () => throw new InvalidOperationException("No legacy root"), () =>
        {
            using var anchor = WindowsNativeEpochFiles.OpenProtected(root);
            return anchor.CreateOrOpenManagedHandoffChild();
        })
        : new(() => true, () => WindowsNativeEpochFiles.OpenProtected(root), managed.RetainFixtureView);

    // Admission proceeds on its first attempt without the optional store.
    // Without a legacy root the managed exclusion is still taken.
    private static void AdmitsOnceWithoutOptionalStorage(string name, WindowsNativeEpochFiles epochs, WindowsNativeEpochFiles files,
        ManagedMailboxStorage storage)
    {
        var waits = new List<TimeSpan>();
        int attempts = 0;
        using (ReleaseAdmit(() => { attempts++; return OptionalAdmission(epochs, storage); }, waits.Add))
        {
            Assert.Equal(1, attempts);
            Assert.Empty(waits);
            if (name == "legacy")
            { Assert.ThrowsAny<IOException>(() => files.AcquireServiceCustody(Path.Combine(files.Root, "exclusion.lock"))); }
        }
        files.AcquireServiceCustody(Path.Combine(files.Root, "exclusion.lock")).Dispose();
    }

    // An enrolled image's handoff storage that another process holds is
    // retried, never taken as unavailable enrollment that starts unenrolled.
    [Fact]
    public void HeldEnrollmentStorageIsRetriedInsteadOfStartingUnenrolled()
    {
        using var files = Handoff(); using var epochs = Bootstrap();
        var before = Snapshot(files.Root, unlockedOnly: true);
        var waits = new List<TimeSpan>();
        int ordinary = 0;
        NativeCustodyContentionException error;
        using (files.AcquireServiceCustody(Path.Combine(files.Root, "exclusion.lock")))
        {
            error = Assert.Throws<NativeCustodyContentionException>(() => NativeCustodyAdmission.Admit(() => ManagedMailboxStartup.Open(
                () => ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView()), _ => null,
                native =>
                {
                    var view = files.RetainFixtureView();
                    try { return WindowsManagedMailboxRun.StartForTests(view, Run(), native: native); }
                    catch { view.Dispose(); throw; }
                },
                _ => { ordinary++; return null; }), LocalDevNativePackageTrust.Default, waits.Add));
        }
        Assert.Equal(0, ordinary);
        Assert.Equal(NativeCustodyAdmission.ContentionWaits, waits);
        Assert.Contains("exclusion.lock", error.Message, StringComparison.Ordinal);
        Preserved(files.Root, before, unlockedOnly: true);
    }

    // The release Service admission with injected optional storage: the legacy
    // exclusion and the unenrolled exclusion both open it.
    private static ManagedMailboxStartup.Admission OptionalAdmission(WindowsNativeEpochFiles epochs, ManagedMailboxStorage storage) =>
        ManagedMailboxStartup.Open(
            () => ManagedMailboxNativeCustody.AcquireForTests(RefusingNativePackageAuthenticator.Instance, epochs.RetainFixtureView()),
            native => WindowsManagedMailboxRun.AcquireLegacyExclusion(native, storage), _ => null,
            native => WindowsManagedMailboxRun.AcquireUnenrolledExclusion(native, storage));

    // Optional storage another process can hold. The managed store is held as
    // Setup holds it, by its anchor's writer lock around handoff creation. The
    // legacy root is held open for deletion, as a rename or removal holds it.
    // Either way the store's open fails with a sharing violation.
    private sealed class HeldOptionalStore : IDisposable
    {
        private readonly WindowsNativeEpochFiles store;
        private readonly bool legacy;
        private HeldOptionalStore(WindowsNativeEpochFiles store, bool legacy, ManagedMailboxStorage storage)
        { this.store = store; this.legacy = legacy; Storage = storage; }
        internal ManagedMailboxStorage Storage { get; }
        // The held store, whose bytes a refused admission must preserve.
        internal string Root => store.Root;
        internal string HeldPath => legacy ? store.Root : Path.Combine(store.Root, "writer.lock");

        internal static HeldOptionalStore Create(string name, WindowsNativeEpochFiles managed)
        {
            if (name == "managed")
            {
                var anchor = WindowsNativeEpochFiles.CreatePrivateFixture();
                return new(anchor, false, new(() => false, () => throw new InvalidOperationException("No legacy root"), anchor.CreateOrOpenManagedHandoffChild));
            }
            // Release the fixture's own pin; every later open pins it afresh.
            var root = Handoff(); root.Dispose();
            return new(root, true, new(() => WindowsNativeEpochFiles.IsPresentDirectory(root.Root), root.RetainFixtureView, managed.RetainFixtureView));
        }

        internal IDisposable Hold() => legacy ? HoldDirectory(store.Root, "delete") : store.AcquireWriter();

        internal FileStream AcquireExclusion()
        {
            using var view = legacy ? store.RetainFixtureView() : store.CreateOrOpenManagedHandoffChild();
            return view.AcquireServiceCustody(Path.Combine(view.Root, "exclusion.lock"));
        }

        public void Dispose() => store.Dispose();
    }

    // Holds a directory the way its owner can: "delete" opens it for deletion
    // sharing everything, as a rename or removal does; "share-none" lists it
    // sharing nothing. Either makes a pin, which shares read and write but
    // not delete, fail with a sharing violation.
    internal static Microsoft.Win32.SafeHandles.SafeFileHandle HoldDirectory(string directory, string mode)
    {
        const uint delete = 0x00010000, list = 0x00000001, shareAll = 7, shareNone = 0;
        var handle = mode == "delete"
            ? CreateFileW(directory, delete, shareAll, 0, OpenExisting, OpenReparsePoint | BackupSemantics, 0)
            : CreateFileW(directory, list, shareNone, 0, OpenExisting, OpenReparsePoint | BackupSemantics, 0);
        if (handle.IsInvalid) { throw new IOException("The directory could not be held.", new Win32Exception()); }
        Assert.Equal(NativeCustodyAdmission.SharingViolation, PinShapedOpenError(directory, directory: true));
        return handle;
    }

    // Holds a file sharing nothing, as an exclusive custody lock owner does.
    internal static FileStream HoldFile(string path)
    {
        var held = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.None);
        Assert.Equal(NativeCustodyAdmission.SharingViolation, PinShapedOpenError(path, directory: false));
        return held;
    }

    // The Win32 error of an open shaped like the custody open of this entry
    // (a directory pin, or an exclusive lock), or 0 when it would succeed.
    private static int PinShapedOpenError(string path, bool directory)
    {
        const uint listAndReadControl = 0x00020001, genericRead = 0x80000000, shareReadWrite = 3, shareNone = 0;
        using var handle = directory
            ? CreateFileW(path, listAndReadControl, shareReadWrite, 0, OpenExisting, OpenReparsePoint | BackupSemantics, 0)
            : CreateFileW(path, genericRead, shareNone, 0, OpenExisting, OpenReparsePoint, 0);
        return handle.IsInvalid ? System.Runtime.InteropServices.Marshal.GetLastPInvokeError() : 0;
    }

    private const uint OpenExisting = 3, OpenReparsePoint = 0x00200000, BackupSemantics = 0x02000000;

    [System.Runtime.InteropServices.DllImport("kernel32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    private static extern Microsoft.Win32.SafeHandles.SafeFileHandle CreateFileW(string path, uint access, uint share,
        nint security, uint creation, uint flags, nint template);

    // The release Service admission over private storage: no enrollment, so
    // the unenrolled exclusion resolves the handoff root.
    private static ManagedMailboxStartup.Admission ReleaseAdmission(WindowsNativeEpochFiles files, WindowsNativeEpochFiles epochs) =>
        ManagedMailboxStartup.Open(
            () => ManagedMailboxNativeCustody.AcquireForTests(RefusingNativePackageAuthenticator.Instance, epochs.RetainFixtureView()),
            _ => null, _ => null, native => WindowsManagedMailboxRun.AcquireUnenrolledExclusion(files.RetainFixtureView(), native));

    private static T ReleaseAdmit<T>(Func<T> admit, Action<TimeSpan> wait) =>
        NativeCustodyAdmission.Admit(admit, RefusingNativePackageAuthenticator.Instance, wait);

    private static Failure ReleaseClassify(Exception error) => NativeCustodyAdmission.Classify(error, RefusingNativePackageAuthenticator.Instance);

    private static FileStream Hold(WindowsNativeEpochFiles files, WindowsNativeEpochFiles epochs, string name) => name == "exclusion"
        ? files.AcquireServiceCustody(Path.Combine(files.Root, "exclusion.lock"))
        : epochs.AcquireWriter();
}

// The held-entry probe opens one handle per contended open and must close it
// before the contention is reported. Handle counts are process-wide, so this
// runs alone, after the parallel tests, with no GC that could finalize a
// leaked handle while it counts.
[CollectionDefinition(nameof(NativeCustodyProbeHandleTests), DisableParallelization = true)]
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class NativeCustodyProbeHandleTestsCollection;

[Collection(nameof(NativeCustodyProbeHandleTests))]
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class NativeCustodyProbeHandleTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    [Fact]
    public void TrustedHeldProbeReleasesItsHandle()
    {
        const int Probes = 256;
        using var files = ManagedMailboxCorrectionTests.Handoff();
        string exclusion = Path.Combine(files.Root, "exclusion.lock");
        using var held = ManagedMailboxCorrectionTests.HoldFile(exclusion);
        // Warm the path so one-time allocations and handles are not counted.
        Assert.ThrowsAny<IOException>(() => files.AcquireServiceCustody(exclusion));
        GC.Collect(); GC.WaitForPendingFinalizers(); GC.Collect();
        Assert.True(GC.TryStartNoGCRegion(64L * 1024 * 1024));
        int before, after;
        try
        {
            before = HandleCount();
            for (int i = 0; i < Probes; i++) { Assert.ThrowsAny<IOException>(() => files.AcquireServiceCustody(exclusion)); }
            after = HandleCount();
        }
        finally
        {
            if (System.Runtime.GCSettings.LatencyMode == System.Runtime.GCLatencyMode.NoGCRegion) { GC.EndNoGCRegion(); }
        }
        Assert.InRange(after - before, int.MinValue, Probes / 8);
    }

    private static int HandleCount()
    {
        using var process = System.Diagnostics.Process.GetCurrentProcess();
        return process.HandleCount;
    }
}
