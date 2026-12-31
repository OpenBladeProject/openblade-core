using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using System.Security.AccessControl;
using System.Security.Principal;
using Microsoft.Win32.SafeHandles;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// The product store's entry checks over a root the test passes in. A test
// cannot create a trusted-owned entry without elevation, so those cases only
// read folders that Windows itself owns. Nothing here opens the real store.
[SupportedOSPlatform("windows")]
public sealed class WindowsNativeStorePresenceTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();

    private static readonly string WindowsOwned = Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles);
    private static readonly string WindowsOwnedJunction = Path.GetPathRoot(WindowsOwned) + "Documents and Settings";
    private readonly WindowsNativeEpochFiles scratch = WindowsNativeEpochFiles.CreatePrivateFixture();
    private string Root => Path.Combine(scratch.Root, "OpenBlade.NativeEpochs");

    // Only the owner decides. A trusted owner with a damaged DACL stays a
    // store, so its history keeps its fence.
    [Theory]
    [InlineData("O:SYD:P(A;OICI;FA;;;SY)", "Present")]
    [InlineData("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)", "Present")]
    [InlineData("O:BAD:(A;OICI;FA;;;WD)", "Present")]
    [InlineData("O:BAD:(D;OICI;FA;;;SY)", "Present")]
    [InlineData("O:BA", "Present")]
    [InlineData("O:S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464D:P(A;;FA;;;SY)", "Present")]
    [InlineData("D:P(A;OICI;FA;;;SY)", "Present")]
    [InlineData("O:S-1-5-21-1-2-3-1001D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)", "Foreign")]
    [InlineData("O:BUD:P(A;OICI;FA;;;SY)", "Foreign")]
    [InlineData("O:LSD:P(A;OICI;FA;;;SY)", "Foreign")]
    public void OnlyAReadableUntrustedOwnerMakesAnEntryForeign(string descriptor, string expected) =>
        Assert.Equal(expected, WindowsNativeEpochFiles.ClassifyStore(new RawSecurityDescriptor(descriptor)).ToString());

    [Theory]
    [InlineData("absent", "Absent")]
    [InlineData("parent-absent", "Absent")]
    [InlineData("folder", "Foreign")]
    [InlineData("folder-with-recipe-dacl", "Foreign")]
    [InlineData("held-folder", "Foreign")]
    [InlineData("file", "Foreign")]
    [InlineData("held-file", "Foreign")]
    [InlineData("junction-to-trusted-folder", "Foreign")]
    [InlineData("dangling-junction", "Foreign")]
    [InlineData("unreadable-folder", "Unreadable")]
    [InlineData("delete-pending-folder", "DeletePending")]
    [InlineData("delete-pending-file", "DeletePending")]
    [InlineData("windows-folder", "Present")]
    [InlineData("windows-junction", "Present")]
    public void EntryIsClassifiedByItsOwnDescriptor(string kind, string expected)
    {
        using var entry = Create(kind);
        Assert.Equal(expected, WindowsNativeEpochFiles.ObserveStore(entry.Path).ToString());
    }

    // An elevated process, such as Setup or a hosted CI runner, reads the owner
    // that the same folder hides from a standard user.
    [Fact]
    public void AFolderSharedWithAdministratorsOnlyNamesItsOwnerOnlyToThem()
    {
        using var entry = Create("shared-with-administrators-only");
        using var identity = WindowsIdentity.GetCurrent();
        var expected = new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator) ? NativeStorePresence.Foreign : NativeStorePresence.Unreadable;
        Assert.Equal(expected, WindowsNativeEpochFiles.ObserveStore(entry.Path));
    }

    // The managed Service has no native history to fence, exactly as when the
    // entry is absent.
    [Theory]
    [InlineData("absent")]
    [InlineData("folder")]
    [InlineData("held-folder")]
    [InlineData("file")]
    [InlineData("junction-to-trusted-folder")]
    public async Task ManagedServiceAndSetupIgnoreAnEntrySetupDidNotCreate(string kind)
    {
        using var entry = Create(kind);
        using var custody = ManagedMailboxNativeCustody.Acquire(RefusingNativePackageAuthenticator.Instance, entry.Path);
        custody.RequireSafe();
        Assert.Empty(custody.Handbacks);
        Assert.Same(NativeHandbackBinding.None, custody.HandbackBinding);
        Assert.Null(await WindowsNativeInstalledSelection.OpenProductAsync(RefusingNativePackageAuthenticator.Instance, entry.Path, CancellationToken.None));
        // Nothing was adopted, repaired or removed.
        if (kind == "folder") { Assert.Empty(Directory.EnumerateFileSystemEntries(entry.Path)); }
    }

    [Theory]
    [InlineData("unreadable-folder")]
    [InlineData("windows-folder")]
    [InlineData("windows-junction")]
    public async Task ManagedServiceAndSetupKeepRefusingAStoreTheyCannotTrust(string kind)
    {
        using var entry = Create(kind);
        var trust = RefusingNativePackageAuthenticator.Instance;
        var service = Record.Exception(() => ManagedMailboxNativeCustody.Acquire(trust, entry.Path).Dispose());
        Assert.NotNull(service);
        Assert.Equal(NativeCustodyAdmission.Failure.Fence, NativeCustodyAdmission.Classify(service, trust));
        var setup = await Record.ExceptionAsync(() => WindowsNativeInstalledSelection.OpenProductAsync(trust, entry.Path, CancellationToken.None));
        Assert.Equal(service.GetType(), setup?.GetType());
        Assert.Equal(service.Message, setup?.Message);
        // A native install leaves the refusal to the open that follows.
        WindowsNativeEpochFiles.CreateStoreIfAbsent(entry.Path);
        Assert.NotNull(Record.Exception(() => WindowsNativeEpochFiles.OpenProductForSetup(entry.Path).Dispose()));
    }

    // A deleted entry its creator still holds open is gone once that handle
    // closes. Until then the managed Service fails its start, so that SCM
    // starts it again, and Setup names what to do. Neither takes it as absent.
    [Theory]
    [InlineData("delete-pending-folder")]
    [InlineData("delete-pending-file")]
    public async Task ADeletePendingEntryIsAbsentOnceItsHandleCloses(string kind)
    {
        var trust = RefusingNativePackageAuthenticator.Instance;
        string path;
        using (var entry = Create(kind))
        {
            path = entry.Path;
            int waits = 0;
            var contention = Record.Exception(() => NativeCustodyAdmission.Admit(() => ManagedMailboxNativeCustody.Acquire(trust, path), trust, _ => waits++));
            Assert.Equal(NativeCustodyAdmission.Failure.Contention, NativeCustodyAdmission.Classify(contention!, trust));
            Assert.True(waits > 0);
            string message = "Another program still holds the deleted folder " + path + " open. The installed version was not changed. Restart the computer, then run Setup again.";
            Assert.Equal(message, (await Assert.ThrowsAsync<IOException>(() => WindowsNativeInstalledSelection.OpenProductAsync(trust, path, CancellationToken.None))).Message);
            Assert.Equal(message, Assert.Throws<IOException>(() => WindowsNativeEpochFiles.CreateStoreIfAbsent(path)).Message);
        }
        Assert.Equal(NativeStorePresence.Absent, WindowsNativeEpochFiles.ObserveStore(path));
        ManagedMailboxNativeCustody.Acquire(trust, path).Dispose();
    }

    // The Service's admission reads a denied owner through this seam. A test is
    // not LocalSystem and holds no backup privilege, so the token is a plain
    // duplicate of this process's own and the owner is supplied.
    [Theory]
    [InlineData("user", "Foreign")]
    [InlineData("S-1-5-32-544", "Present")]
    [InlineData("S-1-5-18", "Present")]
    [InlineData("S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464", "Present")]
    [InlineData("unknown", "Unreadable")]
    [InlineData("read-failed", "Unreadable")]
    [InlineData("privilege-not-held", "Unreadable")]
    [InlineData("token-failed", "Unreadable")]
    [InlineData("not-local-system", "Unreadable")]
    public void ADeniedOwnerIsForeignOnlyWhenTheServiceReadsAnUntrustedOne(string outcome, string expected)
    {
        using var entry = Create("unreadable-folder");
        int reads = 0;
        var denied = new NativeStoreDeniedOwner(
            () => outcome != "not-local-system",
            () => outcome == "privilege-not-held" ? null
                : outcome == "token-failed" ? throw new System.ComponentModel.Win32Exception(5) : NativeStoreDeniedOwner.DuplicateOwnToken(),
            path =>
            {
                reads++;
                Assert.Equal(entry.Path, path);
                // The open runs on the duplicate token only.
                using WindowsIdentity thread = Assert.IsType<WindowsIdentity>(WindowsIdentity.GetCurrent(ifImpersonating: true));
                return outcome switch
                {
                    "user" => thread.User,
                    "unknown" => null,
                    "read-failed" => throw new UnauthorizedAccessException("denied"),
                    _ => new SecurityIdentifier(outcome),
                };
            });
        Assert.Equal(expected, WindowsNativeEpochFiles.ObserveStore(entry.Path, denied).ToString());
        Assert.Equal(outcome is "privilege-not-held" or "token-failed" or "not-local-system" ? 0 : 1, reads);
        Assert.Null(WindowsIdentity.GetCurrent(ifImpersonating: true));
        var trust = RefusingNativePackageAuthenticator.Instance;
        if (expected == "Foreign") { using var custody = ManagedMailboxNativeCustody.Acquire(trust, entry.Path, denied); custody.RequireSafe(); }
        else { Assert.NotNull(Record.Exception(() => ManagedMailboxNativeCustody.Acquire(trust, entry.Path, denied).Dispose())); }
    }

    [Theory]
    [InlineData("absent")]
    [InlineData("folder")]
    [InlineData("held-file")]
    [InlineData("junction-to-trusted-folder")]
    [InlineData("windows-folder")]
    [InlineData("windows-junction")]
    public void OnlyADeniedReadUsesTheBackupPrivilege(string kind)
    {
        using var entry = Create(kind);
        int uses = 0;
        var denied = new NativeStoreDeniedOwner(() => { uses++; return false; }, () => null, _ => null);
        Assert.Equal(WindowsNativeEpochFiles.ObserveStore(entry.Path), WindowsNativeEpochFiles.ObserveStore(entry.Path, denied));
        Assert.Equal(0, uses);
    }

    [Theory]
    [InlineData("folder", true)]
    [InlineData("file", true)]
    [InlineData("dangling-junction", true)]
    [InlineData("windows-folder", false)]
    [InlineData("windows-junction", false)]
    public void ReadOwnerReadsTheEntryItself(string kind, bool own)
    {
        using var entry = Create(kind);
        using var identity = WindowsIdentity.GetCurrent();
        SecurityIdentifier? owner = WindowsNativeEpochFiles.ReadOwner(entry.Path);
        Assert.NotNull(owner);
        Assert.Equal(own, owner == identity.User || owner == identity.Owner);
    }

    // Setup asks for it as an administrator.
    [Fact]
    public void SetupReadsADeniedOwnerOnlyAsAnAdministrator()
    {
        using var entry = Create("unreadable-folder");
        using var identity = WindowsIdentity.GetCurrent();
        bool administrator = new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator);
        Assert.Equal(administrator, NativeStoreDeniedOwner.Setup.Read(entry.Path) is not null);
        Assert.Null(WindowsIdentity.GetCurrent(ifImpersonating: true));
    }

    [Fact]
    public void TheProductReaderDoesNothingForAnotherAccount()
    {
        using var entry = Create("unreadable-folder");
        Assert.Null(WindowsNativeEpochFiles.ReadOwner(entry.Path));
        Assert.Null(NativeStoreDeniedOwner.LocalSystem.Read(entry.Path));
        using (var identity = WindowsIdentity.GetCurrent())
        using (var token = NativeStoreDeniedOwner.OpenBackupToken())
        { Assert.True(token is null || new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator)); }
        Assert.Null(WindowsIdentity.GetCurrent(ifImpersonating: true));
        Assert.Equal(NativeStorePresence.Unreadable, WindowsNativeEpochFiles.ObserveStore(entry.Path, NativeStoreDeniedOwner.LocalSystem));
    }

    [Theory]
    [InlineData("absent")]
    [InlineData("folder")]
    [InlineData("file")]
    [InlineData("junction-to-trusted-folder")]
    [InlineData("unreadable-folder")]
    [InlineData("shared-with-administrators-only")]
    [InlineData("delete-pending-folder")]
    [InlineData("delete-pending-file")]
    public void ManagedAgentIsActiveUnlessTheServiceNamesTheStore(string kind)
    {
        using var entry = Create(kind);
        int reads = 0;
        Assert.Null(WindowsNativeSelectedAgent.OpenProduct(entry.Path, () => { reads++; return "\"C:\\Program Files\\OpenBlade\\OpenBlade.Service.exe\""; }));
        Assert.Equal(kind == "absent" ? 0 : 1, reads);
        Assert.Null(WindowsNativeSelectedAgent.OpenProduct(entry.Path, () => null));
        if (kind == "absent") { return; }
        string service = $"\"{Path.Combine(entry.Path, new string('a', 32), "app", "OpenBlade.Service.exe")}\"";
        Assert.Throws<IOException>(() => WindowsNativeSelectedAgent.OpenProduct(entry.Path, () => service));
    }

    [Theory]
    [InlineData("windows-folder")]
    [InlineData("windows-junction")]
    public void NoAgentIsActiveForAStoreThatCannotBeTrusted(string kind)
    {
        using var entry = Create(kind);
        var refusal = Record.Exception(() => WindowsNativeSelectedAgent.OpenProduct(entry.Path, () => null));
        Assert.True(refusal is IOException or UnauthorizedAccessException, refusal?.ToString() ?? "managed");
        // The folder passes the owner and write checks of every entry, but not
        // the root's exact recipe.
        if (kind == "windows-folder") { Assert.Equal("Native public root DACL differs.", refusal!.Message); }
    }

    [Theory]
    [InlineData("folder")]
    [InlineData("file")]
    [InlineData("junction-to-trusted-folder")]
    public void NativeInstallRefusesAndNamesAnEntrySetupDidNotCreate(string kind)
    {
        using var entry = Create(kind);
        var refusal = Assert.Throws<IOException>(() => WindowsNativeEpochFiles.CreateStoreIfAbsent(entry.Path));
        Assert.Equal($"OpenBlade Setup did not create {entry.Path}. Remove it, then run Setup again.", refusal.Message);
        Assert.Equal(NativeStorePresence.Foreign, WindowsNativeEpochFiles.ObserveStore(entry.Path));
    }

    public void Dispose() => fixtures.Dispose();

    private sealed class Entry(string path, Action? remove = null) : IDisposable
    {
        internal string Path { get; } = path;
        public void Dispose() => remove?.Invoke();
    }

    // Marks the entry for deletion the way that keeps its name until the last
    // handle closes, and returns that handle.
    private static SafeFileHandle DeletePending(string path)
    {
        const uint deleteAndSynchronize = 0x00110000, shareAll = 7, openExisting = 3, backupSemantics = 0x02000000;
        const int fileDispositionInfo = 4;
        SafeFileHandle handle = CreateFileW(path, deleteAndSynchronize, shareAll, 0, openExisting, backupSemantics, 0);
        byte delete = 1;
        if (handle.IsInvalid || !SetFileInformationByHandle(handle, fileDispositionInfo, ref delete, sizeof(byte)))
        { throw new System.ComponentModel.Win32Exception(Marshal.GetLastPInvokeError()); }
        return handle;
    }
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true, ExactSpelling = true)]
    private static extern SafeFileHandle CreateFileW(string path, uint access, uint share, nint security, uint disposition, uint flags, nint template);
    [DllImport("kernel32.dll", SetLastError = true, ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetFileInformationByHandle(SafeFileHandle handle, int informationClass, ref byte information, uint size);

    private Entry Create(string kind)
    {
        switch (kind)
        {
            case "absent": return new(Root);
            case "parent-absent": return new(Path.Combine(Root, "OpenBlade.NativeEpochs"));
            case "folder": Directory.CreateDirectory(Root); return new(Root);
            case "folder-with-recipe-dacl":
                // Everything a standard user can copy from the recipe.
                var copied = WindowsNativeEpochFiles.PublicRootSecurity();
                using (var identity = WindowsIdentity.GetCurrent())
                {
                    copied.SetOwner(identity.User!);
                    copied.AddAccessRule(new(identity.User!, FileSystemRights.FullControl, AccessControlType.Allow));
                }
                new DirectoryInfo(Root).Create(copied);
                return new(Root);
            case "held-folder":
                Directory.CreateDirectory(Root);
                return new(Root, ManagedMailboxCorrectionTests.HoldDirectory(Root, "share-none").Dispose);
            case "file": File.WriteAllText(Root, "not a store"); return new(Root);
            case "held-file": return new(Root, new FileStream(Root, FileMode.CreateNew, FileAccess.ReadWrite, FileShare.None).Dispose);
            case "junction-to-trusted-folder":
                ManagedMailboxCorrectionTests.CreateJunction(Root, WindowsOwned);
                return new(Root, () => Directory.Delete(Root));
            case "dangling-junction":
                string target = Path.Combine(scratch.Root, "target");
                Directory.CreateDirectory(target);
                ManagedMailboxCorrectionTests.CreateJunction(Root, target);
                Directory.Delete(target);
                return new(Root, () => Directory.Delete(Root));
            case "unreadable-folder":
                // OWNER RIGHTS replaces the owner's implicit right to read the
                // descriptor, so nobody can read it. Delete stays for cleanup.
                var hidden = new DirectorySecurity();
                hidden.SetAccessRuleProtection(isProtected: true, preserveInheritance: false);
                hidden.AddAccessRule(new(new SecurityIdentifier("S-1-3-4"), FileSystemRights.Delete | FileSystemRights.Synchronize, AccessControlType.Allow));
                new DirectoryInfo(Root).Create(hidden);
                return new(Root, () => Directory.Delete(Root));
            case "shared-with-administrators-only":
                // SYSTEM and Administrators keep access. OWNER RIGHTS stands in
                // for a second user, whom this DACL shuts out.
                var hiddenFromUsers = new DirectorySecurity();
                hiddenFromUsers.SetSecurityDescriptorSddlForm("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;;0x110000;;;OW)", AccessControlSections.Access);
                new DirectoryInfo(Root).Create(hiddenFromUsers);
                return new(Root, () => Directory.Delete(Root));
            case "delete-pending-folder": Directory.CreateDirectory(Root); return new(Root, DeletePending(Root).Dispose);
            case "delete-pending-file": File.WriteAllText(Root, "not a store"); return new(Root, DeletePending(Root).Dispose);
            case "windows-folder": return new(WindowsOwned);
            case "windows-junction": return new(WindowsOwnedJunction);
            default: throw new ArgumentOutOfRangeException(nameof(kind), kind, null);
        }
    }
}
