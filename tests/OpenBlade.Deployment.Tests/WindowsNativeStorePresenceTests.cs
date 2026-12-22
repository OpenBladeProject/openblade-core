using System.Runtime.Versioning;
using System.Security.AccessControl;
using System.Security.Principal;
using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment.Tests;

// The product store's entry checks over a root the test passes in. A test
// cannot create a trusted-owned entry without elevation, so those cases only
// read folders that Windows itself owns. Nothing here opens the real store.
[SupportedOSPlatform("windows")]
public sealed class WindowsNativeStorePresenceTests : IDisposable
{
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
    [InlineData("unreadable-folder", "Present")]
    [InlineData("windows-folder", "Present")]
    [InlineData("windows-junction", "Present")]
    public void EntryIsClassifiedByItsOwnDescriptor(string kind, string expected)
    {
        using var entry = Create(kind);
        Assert.Equal(expected, WindowsNativeEpochFiles.ObserveStore(entry.Path).ToString());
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
    }

    [Theory]
    [InlineData("absent")]
    [InlineData("folder")]
    [InlineData("file")]
    [InlineData("junction-to-trusted-folder")]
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
    [InlineData("unreadable-folder")]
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

    public void Dispose()
    {
        scratch.Dispose();
        Directory.Delete(scratch.Root, recursive: true);
    }

    private sealed class Entry(string path, Action? remove = null) : IDisposable
    {
        internal string Path { get; } = path;
        public void Dispose() => remove?.Invoke();
    }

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
            case "windows-folder": return new(WindowsOwned);
            case "windows-junction": return new(WindowsOwnedJunction);
            default: throw new ArgumentOutOfRangeException(nameof(kind), kind, null);
        }
    }
}
