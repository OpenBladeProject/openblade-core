
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace OpenBlade.NativeCustody;

internal enum ManagedBootstrapBoundary { IntentPublished, DirectoryCreated, ExclusionCreated, RootPublished, Completed }

internal enum NativeFileBoundary { Created, Written, Flushed, Verified, Renamed, OwnerDirectoryCreated }

// Absent: nothing has the store's name. Foreign: Setup did not create the entry
// that has it. DeletePending: the entry was deleted and is gone as soon as the
// last handle to it closes. Unreadable: the entry exists, but its owner could
// not be read. Present: everything else.
internal enum NativeStorePresence { Absent, Foreign, DeletePending, Unreadable, Present }

// Retained non-reparse NTFS files and namespaces for native package/epoch evidence.
// Private fixtures explicitly use the current-token owner; product paths require privileged owners.
[SupportedOSPlatform("windows")]
internal sealed class WindowsNativeEpochFiles : IDisposable
{
    private const string RootPrefix = "OpenBlade.NativeEpochFixture-";
    private const int PathCapacity = 512;
    private const int MaximumRecordBytes = 16384;
    // Win32 errors that report a missing entry or a missing parent.
    private const int FileNotFound = 2, PathNotFound = 3, AccessDenied = 5;
    // Win32 reports this as AccessDenied, so only the NT status tells it apart.
    private const int StatusDeletePending = unchecked((int)0xC0000056);
    // Access rights shared by every open.
    private const uint ReadControl = 0x00020000, ListDirectory = 0x00000001, GenericRead = 0x80000000, DeleteAccess = 0x00010000;
    private const uint ReadAttributes = 0x00000080, Synchronize = 0x00100000, WriteDac = 0x00040000;
    // An open that requests none of read, write, append, execute or delete
    // access neither checks nor records share access, so no other open, held
    // with any share mode, can make it fail with a sharing violation.
    private const uint AttributeAccess = ReadControl | ReadAttributes | Synchronize;
    // Rights a handle can use while another handle's oplock break is still
    // unacknowledged: its descriptor and attributes, which are all that
    // metadata opens request. Reading or deleting through it waits for the
    // holder.
    private const uint OplockIndependentAccess = ReadControl | WriteDac | ReadAttributes | Synchronize;
    // How long an open that started an oplock break waits for the holder to
    // acknowledge it. An indexer, backup or antivirus holder acknowledges
    // within milliseconds; a holder that never does leaves the open contention
    // after this wait, well inside the Service's first 250 ms retry wait and
    // its whole retry budget.
    internal static readonly TimeSpan OplockBreakWait = TimeSpan.FromMilliseconds(250);
    // How long Publish's rename, or its cleanup's delete, may wait for an
    // oplock break before it is cancelled (WithinPublicationWait). Each
    // completes in milliseconds when uncontended or when its holder
    // acknowledges.
    internal static readonly TimeSpan PublicationOplockWait = TimeSpan.FromSeconds(1);
#if OPENBLADE_NATIVE_PACKAGE_TESTS
    // A test of something else, on a busy host, may wait longer; the oplock
    // tests keep the product wait above.
    internal static AsyncLocal<TimeSpan?> PublicationOplockWaitForTests { get; } = new();
    private static TimeSpan PublicationWait => PublicationOplockWaitForTests.Value ?? PublicationOplockWait;
#else
    private static TimeSpan PublicationWait => PublicationOplockWait;
#endif
    // How often, and for how long, a call past that wait is cancelled before
    // its outcome is reported as unknown.
    private static readonly TimeSpan CancellationRetry = TimeSpan.FromMilliseconds(10), CancellationBound = TimeSpan.FromSeconds(5);
    private const uint ThreadTerminate = 0x0001;
    private const int OperationAborted = 995;
    private readonly SecurityIdentifier? owner;
    private readonly List<IDisposable> retained = [];

    private WindowsNativeEpochFiles(string root, SecurityIdentifier? owner, string? staging)
    {
        Root = root;
        this.owner = owner;
        Staging = staging;
    }

    internal string Root { get; }
    // Where Publish writes a record before renaming it into place: a private
    // directory outside Root that standard users cannot list, or null to stage
    // beside the record, which is safe only where no standard user can list
    // the record's folder (see Publish).
    internal string? Staging { get; }
    // Where Setup keeps the epoch folders it moved out of the store, outside
    // Root for the same reason as ProductStaging.
    internal string Abandoned => IsPrivateFixture ? Root + ".abandoned" : Path.Combine(ManagedHandoffAnchor, "NativeAbandoned");
    internal bool IsPrivateFixture => owner is not null;
#if OPENBLADE_NATIVE_PACKAGE_TESTS
    internal NativeFileBoundary? CrashBoundaryForTests { get; set; }
    internal ManagedBootstrapBoundary? BootstrapCrashForTests { get; set; }
    internal Action<string>? PublishedForTests { get; set; }
    // Called with Publish's unpublished file once it is written and closed,
    // before Publish reopens it.
    internal Action<string>? UnpublishedForTests { get; set; }
    // Called with Publish's verified file just before the rename, once it has
    // its record's DACL: the only time anyone else could open a staged file.
    internal Action<string>? RenamingForTests { get; set; }
    // Called with the name of each entry that was moved out of the store.
    internal Action<string>? MovedAsideForTests { get; set; }
    // A private fixture is gone with its test, and no test can see a power
    // loss. A test host may leave out the wait for the disk in its fixtures:
    // on a slow disk that wait is most of a run. The product's own store
    // always waits, also in a test build.
    internal static bool FixturesSkipTheDiskForTests { get; set; }
    internal static AsyncLocal<Action<string>?> FlushedToDiskForTests { get; } = new();
    internal static bool WaitsForTheDisk(bool privateFixture) => !privateFixture || !FixturesSkipTheDiskForTests;
#endif
    // Every file of the store that must survive a power loss is flushed here.
    private void FlushToDisk(FileStream file)
    {
#if OPENBLADE_NATIVE_PACKAGE_TESTS
        FlushedToDiskForTests.Value?.Invoke(file.Name);
        if (!WaitsForTheDisk(IsPrivateFixture)) { file.Flush(); return; }
#endif
        file.Flush(flushToDisk: true);
    }

    private FileOptions WriteThrough =>
#if OPENBLADE_NATIVE_PACKAGE_TESTS
        !WaitsForTheDisk(IsPrivateFixture) ? FileOptions.None :
#endif
        FileOptions.WriteThrough;

    internal void AtMovedAside(string name)
    {
#if OPENBLADE_NATIVE_PACKAGE_TESTS
        MovedAsideForTests?.Invoke(name);
#endif
    }
    private void AtBoundary(NativeFileBoundary boundary)
    {
#if OPENBLADE_NATIVE_PACKAGE_TESTS
        if (CrashBoundaryForTests == boundary) { throw new IOException("Injected private-filesystem publication failure."); }
#endif
    }

    private void AtBootstrapBoundary(ManagedBootstrapBoundary boundary)
    {
#if OPENBLADE_NATIVE_PACKAGE_TESTS
        if (BootstrapCrashForTests == boundary) { throw new IOException("Injected authenticated handoff bootstrap interruption."); }
#endif
    }

    // ProgramData, below which every product root has a fixed name.
#if OPENBLADE_NATIVE_PACKAGE_TESTS
    // A test may put a private folder of its own in place of ProgramData. The
    // product's own opens then run on it, with the fixture recipe for that
    // owner, and no other folder is trusted more than before.
    internal sealed record PrivateMachineData(string Root, SecurityIdentifier Owner);
    internal static AsyncLocal<PrivateMachineData?> MachineDataForTests { get; } = new();
    private static string MachineData => MachineDataForTests.Value?.Root ?? Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData);
    private static SecurityIdentifier? PrivateOwner(string root) => MachineDataForTests.Value is { } data
        && root.StartsWith(data.Root + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase) ? data.Owner : null;
    private static bool IsPrivateOwner(SecurityIdentifier owner) => owner == MachineDataForTests.Value?.Owner;
#else
    private static string MachineData => Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData);
    private static SecurityIdentifier? PrivateOwner(string root) => null;
    private static bool IsPrivateOwner(SecurityIdentifier owner) => false;
#endif

    // Product callers use only the fixed protected namespace. Its provisioning is
    // an installer operation; this reader never creates an unprotected product root.
    internal static string ProductRoot => Path.Combine(MachineData, "OpenBlade.NativeEpochs");
    internal static string LegacyProductRoot => Path.Combine(MachineData, "OpenBlade", "NativeEpochs");
    // The product root's staging directory (#1041). Users can list the product
    // root and its epoch folders, so Publish stages their records here instead.
    // It is inside the installer-protected OpenBlade machine-data folder, where
    // standard users cannot create entries, and outside the root, whose exact
    // entry checks every build applies, so older builds never see it.
    internal static string ProductStaging => Path.Combine(ManagedHandoffAnchor, "NativeStaging");
    internal static WindowsNativeEpochFiles OpenProduct(string root) => OpenProduct(OpenProtectedProduct(root), protectLegacyWriterLock: false);

    // Setup's open of the product store: it also moves a legacy public writer
    // lock to the private recipe (ProtectLegacyWriterLock) before anything
    // takes that lock. The Service's admission open never changes a DACL.
    internal static WindowsNativeEpochFiles OpenProductForSetup(string root) => OpenProduct(OpenProtectedProduct(root), protectLegacyWriterLock: true);

    // The open for a reader that changes nothing: the signed-in user's, and
    // Setup's before a managed install. It repairs nothing and takes no lock.
    // It opens nothing below the root, so whoever may not read the private
    // owner store can use it too.
    internal static WindowsNativeEpochFiles OpenProductForReading(string root)
    {
        var files = OpenProtectedProduct(root);
        try
        {
            using var lease = files.RetainDirectory(files.Root);
            files.RequirePublicRoot(lease, "Native public root DACL differs.");
            return files;
        }
        catch { files.Dispose(); throw; }
    }

    // Product callers pass ProductRoot; tests pass their own.
    private static WindowsNativeEpochFiles OpenProtectedProduct(string root) => OpenProtected(root, ProductStaging);

    // Opens the store whose root files pins, and owns files: it is returned,
    // or disposed on failure. Product callers pass the product root. A private
    // fixture root has its own root recipe, which VerifyAccess checks whenever
    // the root is pinned.
    internal static WindowsNativeEpochFiles OpenProduct(WindowsNativeEpochFiles files, bool protectLegacyWriterLock)
    {
        try
        {
            using var lease = files.RetainDirectory(files.Root);
            files.RequirePublicRoot(lease, "Native public root DACL differs.");
            if (protectLegacyWriterLock) { files.ProtectLegacyWriterLock(); }
            files.RepairInterruptedOwnerBootstrap();
            return files;
        }
        catch { files.Dispose(); throw; }
    }

    private void RequirePublicRoot(DirectoryLease rootLease, string refusal)
    {
        if (owner is not null) { return; }
        var descriptor = new RawSecurityDescriptor(new HandleSecurity(rootLease.Handles[^1], true).GetSecurityDescriptorBinaryForm(), 0);
        if (!AcceptsPublicRoot(descriptor)) { throw new UnauthorizedAccessException(refusal); }
    }

    internal static WindowsNativeEpochFiles OpenProtected(string root) => OpenProtected(root, staging: null);

    private static WindowsNativeEpochFiles OpenProtected(string root, string? staging)
    {
        root = Path.GetFullPath(root);
        var value = new WindowsNativeEpochFiles(root, PrivateOwner(root), staging);
        try
        {
            var lease = value.PinDirectory(value.Root);
            value.retained.Add(lease);
            RequireNtfs(lease);
            return value;
        }
        // The caller owns root, which may be a product directory: release the
        // pin and leave the directory in place.
        catch { value.Dispose(); throw; }
    }

    // Tells a test which fixtures it created, so it can remove their folders.
    internal static AsyncLocal<Action<WindowsNativeEpochFiles>?> FixtureCreatedForTests { get; } = new();

    // Private-filesystem fixtures have their own current-token owner, never a
    // product path or a persistent machine trust-store change.
    internal static WindowsNativeEpochFiles CreatePrivateFixture()
    {
#if OPENBLADE_NATIVE_PACKAGE_TESTS
        if (FixtureFactoryForTests.Value is { } create) { return create(); }
#endif
        using WindowsIdentity identity = WindowsIdentity.GetCurrent();
        var user = identity.User ?? throw new UnauthorizedAccessException();
        string root = Path.Combine(Path.GetTempPath(), RootPrefix + Guid.NewGuid().ToString("N"));
        var security = new DirectorySecurity();
        security.SetOwner(user);
        security.SetAccessRuleProtection(true, false);
        security.AddAccessRule(new FileSystemAccessRule(user, FileSystemRights.FullControl,
            InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit, PropagationFlags.None, AccessControlType.Allow));
        new DirectoryInfo(root).Create(security);
        var value = new WindowsNativeEpochFiles(root, user, FixtureStaging(root));
        try
        {
            var lease = value.PinDirectory(root);
            value.retained.Add(lease);
            RequireNtfs(lease);
            FixtureCreatedForTests.Value?.Invoke(value);
            return value;
        }
        catch
        {
            // Release the pin and remove the still-empty root this call created.
            value.Dispose();
            try { Directory.Delete(root); } catch (IOException) { } catch (UnauthorizedAccessException) { }
            throw;
        }
    }

#if OPENBLADE_NATIVE_PACKAGE_TESTS
    // Explicit private own-SID fixture inputs. No token/default/product discovery.
    internal static AsyncLocal<Func<WindowsNativeEpochFiles>?> FixtureFactoryForTests { get; } = new();
    internal static WindowsNativeEpochFiles CreateSuppliedPrivateFixture(string root, string sid)
    {
        // A private computer has its store under the product's name.
        bool named = Path.GetFileName(root).StartsWith(RootPrefix, StringComparison.Ordinal)
            || (Path.GetFileName(root) == Path.GetFileName(ProductRoot) && !root.Equals(ProductRoot, StringComparison.OrdinalIgnoreCase));
        if (!Path.IsPathFullyQualified(root) || !named || !sid.StartsWith("S-1-5-21-", StringComparison.Ordinal))
        { throw new InvalidOperationException("Explicit private fixture required."); }
        var user = new SecurityIdentifier(sid);
        var security = new DirectorySecurity(); security.SetOwner(user); security.SetAccessRuleProtection(true, false);
        security.AddAccessRule(new FileSystemAccessRule(user, FileSystemRights.FullControl, InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit, PropagationFlags.None, AccessControlType.Allow));
        RequireAbsent(root);
        new DirectoryInfo(root).Create(security);
        var value = new WindowsNativeEpochFiles(root, user, FixtureStaging(root));
        try { var lease = value.PinDirectory(root); value.retained.Add(lease); RequireNtfs(lease); FixtureCreatedForTests.Value?.Invoke(value); return value; }
        catch { value.Dispose(); throw; }
    }
#endif
    // A private fixture stages beside its root, as the product stages outside
    // its own, so fixtures run the product's publication path.
    private static string FixtureStaging(string root) => root + ".staging";
#if OPENBLADE_NATIVE_PACKAGE_TESTS
    internal WindowsNativeEpochFiles RetainFixtureView()
    {
        if (owner is null) { throw new InvalidOperationException("Only private fixtures admit injected views."); }
        var view = new WindowsNativeEpochFiles(Root, owner, Staging);
        view.retained.Add(view.PinDirectory(Root));
        return view;
    }
#endif

    // Whether root holds the installer's store. ProgramData lets any user
    // create entries, so a name alone proves nothing: Setup creates the root
    // owned by Administrators in one call, and a standard user cannot assign a
    // trusted owner. An entry with a readable untrusted owner is therefore
    // never the store. It is reported as Foreign and left as it is.
    //
    // Only that and an explicit not-found keep the store's history out of a
    // decision. A trusted-owned entry of any kind or DACL is Present: the
    // caller opens it, and every check of that open applies. The entry's own
    // descriptor is read, never a reparse target's, through a handle that no
    // share mode denies.
    //
    // An entry that is being deleted is DeletePending. Nobody can open it, and it
    // is gone once its holder closes it, so custody asks for a retry and Setup
    // for a restart. It never counts as absent.
    //
    // An entry that cannot be read is Unreadable. Custody and a native Setup
    // treat it as Present, because it can be the store. A managed Setup leaves
    // it to its Service. The Tray does not have to decide: the service
    // configuration tells it which backend runs. The Service's
    // admission and Setup pass deniedOwner, which reads the owner of an entry
    // that denies that read with the backup privilege.
    internal static NativeStorePresence ObserveStore(string root, NativeStoreDeniedOwner? deniedOwner = null)
    {
        NativeStorePresence presence;
        using (SafeFileHandle entry = CreateFile(root, AttributeAccess, FileShare.ReadWrite | FileShare.Delete, directory: true, out int error, out _, out int status))
        {
            presence = !entry.IsInvalid ? ClassifyStore(new RawSecurityDescriptor(new HandleSecurity(entry, true).GetSecurityDescriptorBinaryForm(), 0))
                : error is FileNotFound or PathNotFound ? NativeStorePresence.Absent
                : status == StatusDeletePending ? NativeStorePresence.DeletePending
                : error == AccessDenied && deniedOwner?.Read(root) is { } owner ? ClassifyOwner(owner)
                : NativeStorePresence.Unreadable;
        }
        if (presence == NativeStorePresence.Foreign)
        { Trace.TraceWarning("{0} was not created by OpenBlade Setup and is not used.", root); }
        return presence;
    }

    // Whether a service's configured command line names an image in the store
    // at root. Setup puts native images nowhere else, so this alone tells a
    // native Service from every managed one. A store named in an argument
    // counts too: the Tray then starts no Agent.
    internal static bool RunsFromStore(string root, string? serviceCommand) =>
        serviceCommand?.Contains(root + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase) == true;

    internal static NativeStorePresence ClassifyStore(RawSecurityDescriptor descriptor) =>
        ClassifyOwner(descriptor.Owner);

    // A descriptor without an owner is never Foreign.
    private static NativeStorePresence ClassifyOwner(SecurityIdentifier? owner) =>
        owner is not null && !IsTrustedPrincipal(owner) && !IsPrivateOwner(owner) ? NativeStorePresence.Foreign : NativeStorePresence.Present;

    // The owner of the entry itself, never of a reparse target. The open asks
    // for READ_CONTROL and attributes with backup intent, so it can read no
    // content, and null means the owner is unknown.
    internal static SecurityIdentifier? ReadOwner(string path)
    {
        using SafeFileHandle entry = CreateFile(path, AttributeAccess, FileShare.ReadWrite | FileShare.Delete, directory: true, out _, out _);
        return entry.IsInvalid ? null
            : new RawSecurityDescriptor(new HandleSecurity(entry, true, AccessControlSections.Owner).GetSecurityDescriptorBinaryForm(), 0).Owner;
    }

    internal static bool IsPresentDirectory(string path) => ObserveDirectoryPresence(() => File.GetAttributes(path));

    // Directory.Exists suppresses access/I/O failures. Only explicit not-found
    // evidence permits absence; unreadable historical state must not be reset.
    internal static bool ObserveDirectoryPresence(Func<FileAttributes> read)
    {
        FileAttributes attributes;
        try { attributes = read(); }
        catch (FileNotFoundException) { return false; }
        catch (DirectoryNotFoundException) { return false; }
        if ((attributes & (FileAttributes.Directory | FileAttributes.ReparsePoint)) != FileAttributes.Directory)
        { throw new UnauthorizedAccessException("Native root is not a plain directory."); }
        return true;
    }

    internal static void RequireLegacyStoreAbsent() => RequireLegacyStoreAbsent(
        () => IsPresentDirectory(Path.GetDirectoryName(LegacyProductRoot)!),
        () => OpenProtected(Path.GetDirectoryName(LegacyProductRoot)!),
        () => IsPresentDirectory(LegacyProductRoot));

    internal static void RequireLegacyStoreAbsent(Func<bool> parentPresent, Func<IDisposable> pinParent, Func<bool> legacyPresent)
    {
        using var parent = parentPresent() ? pinParent() : null;
        if (legacyPresent())
        { throw new IOException("Historical native epoch storage requires explicit transition; history was preserved."); }
    }

    internal static WindowsNativeEpochFiles CreateOrOpenProductForInstall()
    {
        string parent = Path.GetDirectoryName(ProductRoot)!;
        // ProgramData is a shared creation ancestor, not a private product root.
        using var ancestors = PinUnscoped(parent);
        VerifySharedAncestors(ancestors, parent, ancestors.Handles.Count);
        // Pin a present legacy private parent before deciding the old child is
        // absent. A redirected/unreadable old ancestor is not transition evidence.
        RequireLegacyStoreAbsent();
        CreateStoreIfAbsent(ProductRoot);
        EnsureMachineData();
        return CompleteInstallOpen(OpenProductForSetup(ProductRoot));
    }

    private static void EnsureMachineData()
    {
        // A first install publishes root.bin before Setup protects its machine
        // data folder, which holds the product staging directory. Create that
        // folder with the same recipe Setup applies to it (owner
        // Administrators, protected, full control to SYSTEM and Administrators
        // only), so standard users can neither list nor add to it. An existing
        // folder is left to Setup's own protection; the staging directory's
        // exact private DACL is checked on every publication.
        if (!IsPresentDirectory(ManagedHandoffAnchor))
        {
            RequireAbsent(ManagedHandoffAnchor);
            new DirectoryInfo(ManagedHandoffAnchor).Create(PrivateDirectorySecurity(null));
        }
    }

    // Setup never adopts, repairs or removes an entry it did not create: the
    // user who owns it could still change what it holds.
    internal static void CreateStoreIfAbsent(string root)
    {
        switch (ObserveStore(root))
        {
            case NativeStorePresence.Absent:
                RequireAbsent(root);
                new DirectoryInfo(root).Create(PublicRootSecurity());
                break;
            case NativeStorePresence.Foreign:
                throw new IOException("OpenBlade Setup did not create " + root + ". Remove it, then run Setup again.");
            case NativeStorePresence.DeletePending: throw StoreIsBeingDeleted(root);
            // The caller opens it next, and that open's checks decide.
            case NativeStorePresence.Present or NativeStorePresence.Unreadable: break;
            default: throw new UnreachableException();
        }
    }

    // Setup translates it for the check before a managed install.
    internal const string StoreIsBeingDeletedText = "Another program still holds the deleted folder {0} open. The installed version was not changed. Restart the computer, then run Setup again.";
    internal static IOException StoreIsBeingDeleted(string root) => new(string.Format(System.Globalization.CultureInfo.InvariantCulture, StoreIsBeingDeletedText, root));

    // The product root's installer recipe, which AcceptsPublicRoot admits:
    // protected, owned by Administrators, full control to Administrators and
    // SYSTEM and read to Users, each inherited by every entry.
    internal static DirectorySecurity PublicRootSecurity()
    {
        var administrators = new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null);
        var security = new DirectorySecurity();
        security.SetOwner(administrators);
        security.SetAccessRuleProtection(true, false);
        foreach (var sid in new[] { administrators, new SecurityIdentifier(WellKnownSidType.LocalSystemSid, null) })
        {
            security.AddAccessRule(new FileSystemAccessRule(sid, FileSystemRights.FullControl,
                InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit, PropagationFlags.None, AccessControlType.Allow));
        }
        security.AddAccessRule(new FileSystemAccessRule(new SecurityIdentifier(WellKnownSidType.BuiltinUsersSid, null), FileSystemRights.ReadAndExecute,
            InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit, PropagationFlags.None, AccessControlType.Allow));
        return security;
    }

    // The rest of install's open, after Setup's OpenProduct. It owns files:
    // they are returned, or disposed on failure.
    internal static WindowsNativeEpochFiles CompleteInstallOpen(WindowsNativeEpochFiles files)
    {
        try
        {
            using (var rootLease = files.RetainDirectory(files.Root))
            {
                files.RequirePublicRoot(rootLease, "Native public root DACL differs from its exact installer recipe.");
                // Install's unscoped lease holds ProgramData attribute-only, so
                // it does not stop a rename. Check the same ancestors again
                // through this lease, whose root pin NTFS-protects them.
                VerifySharedAncestors(rootLease, Path.GetDirectoryName(files.Root)!, rootLease.Handles.Count - 1);
            }
            files.CompleteBootstrap();
            return files;
        }
        catch { files.Dispose(); throw; }
    }

    private void CompleteBootstrap()
    {
        string transition = Path.Combine(Root, "root.bin");
        byte[] expected = NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent");
        if (!File.Exists(transition)) { Publish(transition, expected); }
        using var record = OpenFile(transition);
        RequireExact(record, expected);
        EnsureOwnerStore();
    }

    // Finishes, for Setup, a store that an earlier run began to create. It holds
    // no owner folder yet and nothing but the two files that come before it, so
    // no epoch was ever reserved in it.
    internal void CompleteInterruptedBootstrap()
    {
        if (Directory.EnumerateFileSystemEntries(Root).Any(entry => Path.GetFileName(entry) is not ("root.bin" or "writer.lock"))) { return; }
        if (IsPrivateFixture) { CompleteBootstrap(); return; }
        RequireLegacyStoreAbsent();
        EnsureMachineData();
        CompleteInstallOpen(this);
    }

    // The installer-protected machine-data namespace is the creation anchor.
    // Never create a migration leaf directly under writable ProgramData.
    internal static string ManagedHandoffAnchor => Path.Combine(MachineData, "OpenBlade");
    internal static string ManagedHandoffRoot => Path.Combine(ManagedHandoffAnchor, "ManagedHandoff");
    internal static string LegacyManagedHandoffRoot => Path.Combine(MachineData, "OpenBlade.ManagedHandoff");
    internal static WindowsNativeEpochFiles CreateOrOpenManagedHandoff()
    {
        using var anchor = OpenProtected(ManagedHandoffAnchor);
        return anchor.CreateOrOpenManagedHandoffChild();
    }
    private static readonly byte[] HandoffCreation = NativeCanonical.Lines("OpenBlade.ManagedMailboxBootstrap.v2", "protected-installer-anchor", "ManagedHandoff");
    private static readonly byte[] HandoffComplete = NativeCanonical.Lines("OpenBlade.ManagedMailboxBootstrapComplete.v2", NativeCanonical.Digest(HandoffCreation));
    private static readonly byte[] HandoffMarker = NativeCanonical.Lines("OpenBlade.ManagedMailboxRoot.v2", NativeCanonical.Digest(HandoffCreation));

    // The same store for a reader that creates nothing. CreateOrOpen gives the
    // Service a store with history only when its creation was completed; any
    // other one it finishes empty or refuses, so here that is no store.
    // It takes the writer locks that CreateOrOpen takes, at the same place, so
    // a lock that cannot be taken makes the folder unavailable for both. A
    // missing lock is one that CreateOrOpen adds. The folder's own lock stays
    // with the returned view, which keeps the records as they are.
    internal static WindowsNativeEpochFiles OpenManagedHandoffForReading()
    {
        using var anchor = OpenProtected(ManagedHandoffAnchor);
        return anchor.OpenManagedHandoffChildForReading();
    }
    internal WindowsNativeEpochFiles OpenManagedHandoffChildForReading()
    {
        using var anchor = RetainDirectory(Root);
        using var writer = AcquireExistingWriter();
        string child = Path.Combine(Root, "ManagedHandoff");
        using (var held = OpenFile(Path.Combine(Root, "managed-handoff-bootstrap-v2.bin"))) { RequireExact(held, HandoffCreation); }
        using (var held = OpenFile(Path.Combine(Root, "managed-handoff-complete-v2.bin"))) { RequireExact(held, HandoffComplete); }
        var files = new WindowsNativeEpochFiles(child, owner, staging: null);
        try
        {
            files.retained.Add(files.PinDirectory(child));
            if (files.AcquireExistingWriter() is { } childWriter) { files.retained.Add(childWriter); }
            using (var held = files.OpenFile(Path.Combine(child, "handoff-root.bin"))) { RequireExact(held, HandoffMarker); }
            return files;
        }
        catch { files.Dispose(); throw; }
    }
    internal WindowsNativeEpochFiles CreateOrOpenManagedHandoffChild()
    {
        using var anchor = RetainDirectory(Root);
        using var writer = AcquireWriter();
        string child = Path.Combine(Root, "ManagedHandoff");
        string intent = Path.Combine(Root, "managed-handoff-bootstrap-v2.bin");
        string completed = Path.Combine(Root, "managed-handoff-complete-v2.bin");
        byte[] creation = HandoffCreation;
        byte[] complete = HandoffComplete;
        if (!Present(intent))
        {
            // A pre-existing leaf without this positive creation intent is never
            // adopted, even if its owner could subsequently be made privileged.
            RequireAbsent(child);
            RequireAbsent(completed);
            PublishCustody(intent, creation);
            AtBootstrapBoundary(ManagedBootstrapBoundary.IntentPublished);
        }
        using (var held = OpenFile(intent)) { RequireExact(held, creation); }
        if (Present(completed))
        {
            using var held = OpenFile(completed); RequireExact(held, complete);
            if (!IsPresentDirectory(child)) { throw new IOException("Completed handoff namespace disappeared; no bootstrap reset."); }
        }
        if (!IsPresentDirectory(child))
        {
            RequireAbsent(child);
            var administrators = new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null);
            var security = new DirectorySecurity();
            security.SetOwner(owner ?? administrators);
            security.SetAccessRuleProtection(true, false);
            foreach (var sid in owner is null ? new[] { administrators, new SecurityIdentifier(WellKnownSidType.LocalSystemSid, null) } : new[] { owner })
            {
                security.AddAccessRule(new FileSystemAccessRule(sid, FileSystemRights.FullControl,
                    InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit, PropagationFlags.None, AccessControlType.Allow));
            }
            new DirectoryInfo(child).Create(security);
            AtBootstrapBoundary(ManagedBootstrapBoundary.DirectoryCreated);
        }
        // The handoff child is private, so its records stage beside them.
        var files = new WindowsNativeEpochFiles(child, owner, staging: null);
        try
        {
            files.retained.Add(files.PinDirectory(child));
            using var childWriter = files.AcquireWriter();
            string marker = Path.Combine(child, "handoff-root.bin");
            byte[] markerBytes = HandoffMarker;
            if (!Present(completed))
            {
                // Only this creation prefix can precede completion. Interrupted
                // publication bytes remain unchanged; they grant no run authority.
                foreach (string entry in Directory.EnumerateFileSystemEntries(child).Take(33))
                {
                    string name = Path.GetFileName(entry);
                    if (name is "writer.lock" or "exclusion.lock" or "handoff-root.bin") { continue; }
                    if (!name.StartsWith("receipt-", StringComparison.Ordinal) || !name.EndsWith(".tmp", StringComparison.Ordinal))
                    { throw new IOException("Unknown interrupted handoff bootstrap was preserved."); }
                    using var residue = files.OpenFile(entry);
                    byte[] bytes = residue.Length == 0 ? [] : ReadBounded(residue);
                    if (bytes.Length > markerBytes.Length || !markerBytes.AsSpan(0, bytes.Length).SequenceEqual(bytes))
                    { throw new IOException("Unmatched bootstrap residue was preserved."); }
                }
                if (Directory.EnumerateFileSystemEntries(child).Take(33).Count() > 32) { throw new IOException("Bootstrap residue exceeds its bound."); }
                string exclusion = Path.Combine(child, "exclusion.lock");
                if (!Present(exclusion))
                {
                    // A zero-byte private mutex has no partial payload boundary.
                    // Its existence is exclusion only, never a drain certificate.
                    using var created = files.CreatePublicationFile(exclusion, privateCustody: true);
                    files.FlushToDisk(created);
                    AtBootstrapBoundary(ManagedBootstrapBoundary.ExclusionCreated);
                }
                using (var custody = files.AcquireServiceCustody(exclusion))
                { if (custody.Length != 0) { throw new IOException("Bootstrap exclusion differs."); } }
                if (!Present(marker)) { files.PublishCustody(marker, markerBytes); AtBootstrapBoundary(ManagedBootstrapBoundary.RootPublished); }
                using (var held = files.OpenFile(marker)) { RequireExact(held, markerBytes); }
                PublishCustody(completed, complete);
                AtBootstrapBoundary(ManagedBootstrapBoundary.Completed);
            }
            using (var held = files.OpenFile(marker)) { RequireExact(held, markerBytes); }
            return files;
        }
        catch { files.Dispose(); throw; }
    }

    internal WindowsNativeEpochFiles RetainView()
    {
        var view = new WindowsNativeEpochFiles(Root, owner, Staging);
        view.retained.Add(view.PinDirectory(Root));
        return view;
    }

    // Opens a later view of this same root in this same trust mode, after this
    // instance may be disposed. It repeats the original open's exact-path,
    // non-reparse and NTFS checks, so tests and the product run one path.
    internal Func<WindowsNativeEpochFiles> ReopenLater()
    {
        string root = Root;
        SecurityIdentifier? trust = owner;
        string? staging = Staging;
        return () =>
        {
            var view = new WindowsNativeEpochFiles(root, trust, staging);
            try
            {
                var lease = view.PinDirectory(root);
                view.retained.Add(lease);
                RequireNtfs(lease);
                return view;
            }
            catch { view.Dispose(); throw; }
        };
    }

    internal static bool AcceptsPublicRoot(RawSecurityDescriptor descriptor)
    {
        if (descriptor.Owner?.Value != "S-1-5-32-544" || !descriptor.ControlFlags.HasFlag(ControlFlags.DiscretionaryAclProtected)
            || descriptor.DiscretionaryAcl is not { Count: 3 } acl) { return false; }
        var seen = new HashSet<string>();
        foreach (GenericAce entry in acl)
        {
            if (entry is not CommonAce ace || ace.IsCallback || ace.AceQualifier != AceQualifier.AccessAllowed
                || ace.AceFlags != (AceFlags.ContainerInherit | AceFlags.ObjectInherit) || !seen.Add(ace.SecurityIdentifier.Value)) { return false; }
            if (ace.SecurityIdentifier.Value is "S-1-5-18" or "S-1-5-32-544")
            { if (ace.AccessMask != (int)FileSystemRights.FullControl) { return false; } }
            else if (ace.SecurityIdentifier.Value != "S-1-5-32-545" || ace.AccessMask != (int)(FileSystemRights.ReadAndExecute | FileSystemRights.Synchronize)) { return false; }
        }
        return true;
    }
    // Checks the lease's first count handles, C:\ through ProgramData (last),
    // the last of them as the ProgramData creation ancestor. Each handle was
    // opened by path, and an ancestor can be renamed until a pin below it is
    // open, so each must still name its own path; checked under the root pin,
    // that proves they are the root's actual ancestors.
    internal static void VerifySharedAncestors(DirectoryLease lease, string last, int count)
    {
        var paths = AncestorPaths(last);
        if (paths.Count != count) { throw new IOException("Native root ancestry differs from its lease: " + last); }
        for (int i = 0; i < count; i++)
        {
            if (!string.Equals(FinalPath(lease.Handles[i]), @"\\?\" + paths[i], StringComparison.OrdinalIgnoreCase))
            { throw new IOException("A native root ancestor moved while it was checked: " + paths[i]); }
        }
        for (int i = 0; i < count; i++)
        {
            var descriptor = new RawSecurityDescriptor(new HandleSecurity(lease.Handles[i], true).GetSecurityDescriptorBinaryForm(), 0);
            RequireSharedAncestor(descriptor, programData: i + 1 == count);
        }
    }

    // path and each of its ancestors, the volume root first.
    private static List<string> AncestorPaths(string path)
    {
        var paths = new List<string>();
        for (string? current = path; current is not null; current = Path.GetDirectoryName(current)) { paths.Add(current); }
        paths.Reverse();
        return paths;
    }

    // SYSTEM, Administrators and TrustedInstaller: the only owners, and the
    // only principals with write access, that the product's trust mode admits.
    private static bool IsTrustedPrincipal(SecurityIdentifier? sid) => sid?.Value is "S-1-5-18" or "S-1-5-32-544"
        or "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

    internal static void RequireSharedAncestor(RawSecurityDescriptor descriptor, bool programData)
    {
        if (!IsTrustedPrincipal(descriptor.Owner) || descriptor.DiscretionaryAcl is null) { throw new UnauthorizedAccessException("Untrusted native root ancestry."); }
        // Only the fixed ProgramData creation ancestor admits ordinary WEA/WA
        // metadata grants. Private/product/token policies remain strict.
        int forbidden = (0x40000000 | 0x10000000 | 0x000D0156) & ~(programData ? 0x116 : 4);
        foreach (GenericAce entry in descriptor.DiscretionaryAcl)
        {
            if (entry is not CommonAce ace || ace.IsCallback) { throw new UnauthorizedAccessException("Unsupported ancestor ACE."); }
            if (ace.AceQualifier == AceQualifier.AccessAllowed && (ace.AceFlags & AceFlags.InheritOnly) == 0
                && !IsTrustedPrincipal(ace.SecurityIdentifier) && (ace.AccessMask & forbidden) != 0) { throw new UnauthorizedAccessException("Native root ancestor permits unprivileged replacement."); }
        }
    }

    internal void EnsureOwnerStore()
    {
        string path = Path.Combine(Root, "owner");
        if (!Directory.Exists(path))
        {
            using var writer = AcquireWriter();
            using (var marker = OpenFile(Path.Combine(Root, "root.bin")))
            { RequireExact(marker, NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent")); }
            if (!Directory.EnumerateFileSystemEntries(Root).Select(Path.GetFileName).Order(StringComparer.Ordinal)
                    .SequenceEqual(new[] { "root.bin", "writer.lock" }))
            { throw new IOException("Owner initialization requires a never-selected native bootstrap."); }
            RequireAbsent(path);
            var administrators = new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null);
            var security = new DirectorySecurity();
            security.SetOwner(owner ?? administrators);
            security.SetAccessRuleProtection(true, false);
            foreach (var sid in owner is null ? new[] { administrators, new SecurityIdentifier(WellKnownSidType.LocalSystemSid, null) } : new[] { owner })
            {
                security.AddAccessRule(new FileSystemAccessRule(sid, FileSystemRights.FullControl,
                InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit, PropagationFlags.None, AccessControlType.Allow));
            }
            new DirectoryInfo(path).Create(security);
            AtBoundary(NativeFileBoundary.OwnerDirectoryCreated);
        }
        using var directory = RetainDirectory(path);
        string lockPath = Path.Combine(path, "writer.lock");
        if (!Present(lockPath)) { RepairInterruptedOwnerBootstrap(); }
        // Absence of a native history is NOT a managed-drain certificate.
    }

    // Only an authenticated never-selected bootstrap may acquire its missing lock.
    // Epoch namespace exclusion precedes creation; historical ownership is never reset.
    internal void RepairInterruptedOwnerBootstrap()
    {
        string ownerPath = Path.Combine(Root, "owner");
        if (!Present(ownerPath) || Present(Path.Combine(ownerPath, "writer.lock"))) { return; }
        using var writer = AcquireWriter();
        if (!MissesOnlyOwnerLock()) { return; }
        string path = Path.Combine(ownerPath, "writer.lock");
        using (var created = CreatePublicationFile(path, privateCustody: true)) { FlushToDisk(created); }
        // Validate the original lock and complete bootstrap under both boundaries.
        // AcquireRetiredOwner accepts known-empty history without fabricating a record.
        using var original = NativeOwnerCustody.AcquireRetiredOwner(this);
        using var check = OpenFile(Path.Combine(Root, "root.bin"));
        RequireExact(check, NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent"));
        if (!Directory.EnumerateFileSystemEntries(Root).Select(Path.GetFileName).Order(StringComparer.Ordinal)
                .SequenceEqual(new[] { "owner", "root.bin", "writer.lock" })
            || Directory.EnumerateFileSystemEntries(ownerPath).Any(p => Path.GetFileName(p) != "writer.lock"))
        { throw new IOException("Native bootstrap changed during initialization; history was preserved."); }
    }

    // Whether an interrupted bootstrap left this store without its owner lock
    // and with nothing else in it. Such a store has no history, and the
    // Service's own open adds the lock. Refuses any other store without it.
    internal bool MissesOnlyOwnerLock()
    {
        string ownerPath = Path.Combine(Root, "owner");
        if (!Present(ownerPath) || Present(Path.Combine(ownerPath, "writer.lock"))) { return false; }
        using var directory = RetainDirectory(ownerPath);
        using (var marker = OpenFile(Path.Combine(Root, "root.bin")))
        { RequireExact(marker, NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent")); }
        if (!Directory.EnumerateFileSystemEntries(Root).Select(Path.GetFileName).Where(name => name != "writer.lock").Order(StringComparer.Ordinal)
                .SequenceEqual(new[] { "owner", "root.bin" })
            || Directory.EnumerateFileSystemEntries(ownerPath).Any())
        { throw new IOException("Interrupted native bootstrap has unknown history; no owner lock was created."); }
        return true;
    }

    internal static bool Present(string path)
    {
        try { _ = File.GetAttributes(path); return true; }
        catch (FileNotFoundException) { return false; }
        catch (DirectoryNotFoundException) { return false; }
    }

    private static void RequireNtfs(DirectoryLease lease)
    {
        var fileSystem = new StringBuilder(16);
        if (!GetVolumeInformationByHandleW(lease.Handles[^1], null, 0, out _, out _, out _, fileSystem, (uint)fileSystem.Capacity)
            || fileSystem.ToString() != "NTFS")
        { throw new IOException("Native epoch storage requires NTFS."); }
    }

    public void Dispose()
    {
        for (int i = retained.Count - 1; i >= 0; i--) { retained[i].Dispose(); }
        retained.Clear();
    }

    internal DirectoryLease RetainDirectory(string path) => PinDirectory(path);
    // isPrivate gives the folder the private recipe, which its entries inherit.
    internal void CreateDirectoryOnce(string path, bool isPrivate = false)
    {
        RequireInRoot(path);
        using var parent = PinDirectory(Path.GetDirectoryName(path)!);
        // Reserve the name permanently before constructing children. A reservation
        // is never reused, also not after a failed preparation. It leaves the store
        // only together with its whole epoch (WindowsNativeAbandonedPreparation).
        string claim = path + ".reserved";
        using (var file = new FileStream(claim, FileMode.CreateNew, FileAccess.Write, FileShare.Read)) { FlushToDisk(file); }
        RequireAbsent(path);
        CreateDirectory(path, isPrivate);
        using var check = PinDirectory(path);
    }

    // The recipe is part of the creation, so nobody can open the folder or an
    // entry of it in between.
    private void CreateDirectory(string path, bool isPrivate)
    {
        if (isPrivate) { new DirectoryInfo(path).Create(PrivateDirectorySecurity(owner)); }
        else { Directory.CreateDirectory(path); }
    }

    // Finishes a CreateDirectoryOnce this same Setup run could not complete: a
    // claim left without its folder, or neither. A folder without its claim,
    // or a claim that is not empty, was not left by it and refuses. A folder
    // that is there keeps the access it was made with.
    internal void CompleteDirectoryOnce(string path, bool isPrivate = false)
    {
        RequireInRoot(path);
        string claim = path + ".reserved";
        if (!Present(claim)) { CreateDirectoryOnce(path, isPrivate); return; }
        using var held = OpenFile(claim);
        if (held.Length != 0) { throw new IOException("Native permanent reservation differs."); }
        using var parent = PinDirectory(Path.GetDirectoryName(path)!);
        if (!IsPresentDirectory(path)) { CreateDirectory(path, isPrivate); }
        using var check = PinDirectory(path);
    }

    internal FileStream AcquireWriter()
    {
        string path = Path.Combine(Root, "writer.lock");
        if (!File.Exists(path))
        {
            // Whoever can open an admission lock can hold admission, so it gets
            // the private recipe rather than its directory's inherited DACL,
            // which on the public native root grants Users read.
            using var created = CreatePublicationFile(path, privateCustody: true);
            FlushToDisk(created);
        }
        // Native lifecycle authority is not inferred from this filesystem lock.
        var handle = OpenChecked(path, false, this, exclusive: true);
        return new NativeEpochStream(handle);
    }

    // For a reader that creates nothing. Without the lock no other process can
    // hold it, so there is nobody to wait for.
    internal FileStream? AcquireExistingWriter()
    {
        string path = Path.Combine(Root, "writer.lock");
        return Present(path) ? new NativeEpochStream(OpenChecked(path, false, this, exclusive: true)) : null;
    }

    internal FileStream AcquireServiceCustody(string path, bool authenticatedLegacyCleanup = false) =>
        new NativeEpochStream(OpenChecked(path, false, this, exclusive: true, privateCustody: true, legacyCustody: authenticatedLegacyCleanup));

    // Whether AcquireServiceCustody could take the lock once its holder ends:
    // the same checks of its path, type, owner and access, through an open that
    // takes no part in sharing. It neither waits for a holder nor keeps anyone
    // from taking the lock.
    internal void RequireServiceCustody(string path)
    {
        using SafeFileHandle judged = OpenChecked(path, directory: false, this, privateCustody: true, metadataAccess: AttributeAccess);
    }

    // SAME lock as native durable Store::open. Recovery never creates it.
    internal FileStream AcquireOwnerWriter() =>
        new NativeEpochStream(OpenChecked(Path.Combine(Root, "owner", "writer.lock"), false, this, exclusive: true));

    internal byte[]? ReadCurrent()
    {
        string path = Path.Combine(Root, "current.bin");
        try { _ = File.GetAttributes(path); }
        catch (FileNotFoundException) { return null; }
        catch (DirectoryNotFoundException) { return null; }
        using var file = new NativeEpochStream(OpenChecked(path, false, this, mutable: true));
        return ReadBounded(file, 16384);
    }

    internal void PublishCurrent(byte[] bytes) => Publish(Path.Combine(Root, "current.bin"), bytes, replace: true);

    internal void WriteEvidence(string path, Stream source)
    {
        using var held = WriteHeldEvidence(path, source.CopyTo);
    }

    // Writes a new evidence file and returns a checked read handle to it that
    // the caller keeps. The file is never without one of these handles from
    // the moment it is created, so a user who can read it (the public root
    // grants Users read) can never open it sharing nothing and make the check
    // fail (#1062). The writer shares read, so the check handle, which must
    // share write while the writer is open, opens before the writer closes;
    // the returned handle shares read only and opens before the check handle
    // closes. Each open is OpenChecked's, with its owner, DACL, path, link and
    // reparse checks.
    // A failed call removes the file it created, so a full disk leaves no torn
    // evidence behind. A power loss can.
    internal FileStream WriteHeldEvidence(string path, Action<Stream> write)
    {
        RequireInRoot(path);
        using var directory = PinDirectory(Path.GetDirectoryName(path)!);
        SafeFileHandle? alongside = null;
        bool created = false;
        try
        {
            using (var destination = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.Read,
                81920, WriteThrough))
            {
                created = true;
                write(destination);
                FlushToDisk(destination);
                alongside = OpenChecked(path, directory: false, this, alongsideWriter: true);
            }
            return new NativeEpochStream(OpenChecked(path, directory: false, this));
        }
        catch (Exception failure) when (created)
        {
            alongside?.Dispose();
            try { DeleteUnpublished(path); }
            catch (Exception cleanupFailure) { throw new AggregateException(failure, cleanupFailure); }
            throw;
        }
        finally { alongside?.Dispose(); }
    }

    // A new, empty file that only this handle can read or write, for bytes that
    // are not evidence yet. It is gone when the handle closes, also when the
    // process ends early. A power loss can leave it, and the next call with the
    // same name replaces it. Only for a private store: closing it would wait for
    // a holder's oplock, and in a private store nobody else can open an entry.
    internal FileStream CreateTransientFile(string path)
    {
        RequireInRoot(path);
        using var directory = PinDirectory(Path.GetDirectoryName(path)!);
        var file = new FileStream(path, FileMode.Create, FileAccess.ReadWrite, FileShare.None, 81920, FileOptions.DeleteOnClose);
        try { VerifyHeldFile(file, path); return file; }
        catch { file.Dispose(); throw; }
    }

    internal void RemoveFile(string path)
    {
        RequireInRoot(path);
        DeleteUnpublished(path);
    }

    // Removes the files of one folder of this store, the marker first. The marker
    // says that the others are whole, so an interruption never leaves it alone.
    internal void EmptyDirectory(string path, string marker)
    {
        RequireInRoot(path);
        using var pinned = PinDirectory(path);
        string first = Path.Combine(path, marker);
        if (Present(first)) { DeleteUnpublished(first); }
        foreach (string file in Directory.EnumerateFiles(path)) { DeleteUnpublished(file); }
    }

    // The same checks on the leaf of a directory lease the caller holds.
    internal void VerifyHeldDirectory(DirectoryLease lease, string path)
    {
        RequireInRoot(path);
        SafeFileHandle leaf = lease.Handles[^1];
        RequireExactEntry(leaf, path, directory: true);
        VerifyAccess(leaf, directory: true, path, privateCustody: false, legacyCustody: false);
    }

    // Repeats OpenChecked's checks on a handle the caller already holds:
    // exact non-reparse path, a single-link file, and its owner and DACL.
    internal void VerifyHeldFile(FileStream file, string path)
    {
        RequireInRoot(path);
        RequireExactEntry(file.SafeFileHandle, path, directory: false);
        VerifyAccess(file.SafeFileHandle, directory: false, path, privateCustody: false, legacyCustody: false);
    }


    internal DirectoryLease PinDirectory(string path)
    {
        RequireInRoot(path);
        var lease = new DirectoryLease();
        try
        {
            PinAncestors(path, lease, this);
            return lease;
        }
        catch
        {
            lease.Dispose();
            throw;
        }
    }

    // Install-time lease on a shared creation ancestor and its own ancestors,
    // none of them in a custody scope, so every handle is attribute-only.
    internal static DirectoryLease PinUnscoped(string path)
    {
        var lease = new DirectoryLease();
        try { PinAncestors(path, lease, null); return lease; }
        catch { lease.Dispose(); throw; }
    }

    // Only a lease's leaf inside its scope takes part in share accounting. Its
    // ancestors, and an unscoped leaf, are held with AttributeAccess, so a
    // standard user holding C:\, ProgramData or a Users-readable ancestor with
    // FILE_SHARE_NONE cannot make the pin fail and so cannot delay admission.
    // No ancestor loses rename or delete protection against untrusted
    // principals. Once the leaf is pinned, nobody can rename or delete one:
    // NTFS refuses to rename a directory while any handle below it is open,
    // whatever that handle's access, and a directory with an open entry below
    // it is not empty, so it cannot be deleted. Until then, the ancestors that
    // VerifyAccess (in scope) and RequireSharedAncestor (install) check admit
    // DELETE and DELETE_CHILD for trusted principals only, and each open checks
    // its final path, so an earlier move cannot redirect the leaf.
    // The leaf keeps its pin, which denies delete sharing, so nobody with DELETE
    // on it or DELETE_CHILD on its parent can rename it while it is held. The
    // only unscoped leaf is install's ProgramData, whose rename needs DELETE
    // or DELETE_CHILD that RequireSharedAncestor proves only trusted principals
    // hold; install checks it again under the root pin. A Users-readable leaf,
    // such as the public native root, can still be held: see
    // docs/windows-native-origin-status.md.
    private static void PinAncestors(string path, DirectoryLease lease, WindowsNativeEpochFiles? scope)
    {
        var paths = AncestorPaths(path);
        for (int i = 0; i < paths.Count; i++)
        {
            bool inScope = scope is not null && scope.IsInRoot(paths[i]);
            bool sharedLeaf = inScope && i == paths.Count - 1;
            lease.Handles.Add(OpenChecked(paths[i], directory: true, inScope ? scope : null,
                metadataAccess: sharedLeaf ? 0 : AttributeAccess));
        }
    }

    // Caller retains the containing DirectoryLease through the read and its decision.
    internal FileStream OpenFile(string path)
    {
        RequireInRoot(path);
        return new NativeEpochStream(OpenChecked(path, directory: false, this));
    }

    internal FileStream RetainFile(string path)
    {
        var file = OpenFile(path);
        retained.Add(file);
        return file;
    }

    internal void PublishCustody(string path, byte[] bytes) => Publish(path, bytes, privateCustody: true);

    internal void Publish(string path, byte[] bytes, bool replace = false, bool privateCustody = false)
    {
        if (bytes.Length is < 1 or > MaximumRecordBytes)
        {
            throw new InvalidDataException("Native epoch exceeds the publication size bound.");
        }
        RequireInRoot(path);
        string directory = Path.GetDirectoryName(path)!;
        using var lease = PinDirectory(directory);
        if (!replace) { RequireAbsent(path); }
        // A file staged in a folder standard users can list can be held by
        // any of them: list access grants attribute access to each entry, and
        // an attribute-only handle takes an oplock that no share mode refuses.
        // A held file makes the rename fail and is kept, and the record folder
        // must hold only known names (#1041). So a store whose folders users
        // can list stages in its private staging directory, which they cannot
        // list, and the rename by handle moves the file into place in one
        // step on the same volume. A file kept there is never evidence.
        using var stagingLease = Staging is null ? null : RetainStaging(lease);
        string temporary = Path.Combine(Staging ?? directory, "receipt-" + Guid.NewGuid().ToString("N") + ".tmp");
        bool inheritDestination = Staging is not null && !privateCustody;
        bool created = false;
        try
        {
            using (var stream = CreatePublicationFile(temporary, privateCustody))
            {
                created = true;
                AtBoundary(NativeFileBoundary.Created);
                stream.Write(bytes);
                AtBoundary(NativeFileBoundary.Written);
                FlushToDisk(stream);
                AtBoundary(NativeFileBoundary.Flushed);
            }
#if OPENBLADE_NATIVE_PACKAGE_TESTS
            UnpublishedForTests?.Invoke(temporary);
#endif
            using var retained = new NativeEpochStream(OpenChecked(temporary, directory: false, this, delete: true, privateCustody: privateCustody,
                writeDac: inheritDestination));
            RequireExact(retained, bytes);
            AtBoundary(NativeFileBoundary.Verified);
            // A staged file inherited the staging directory's private DACL.
            // Give it the one it would have inherited in its record folder
            // before it is renamed there, so the record is never in place with
            // the wrong DACL. From this write until the rename, a user who
            // learns its random name, which a change notification can reveal,
            // can open it by path and hold it, and wins that race reliably.
            // The rename then fails as contention and the file stays in
            // staging, never in the record folder; the caller sees the same
            // failure as for any held record.
            if (inheritDestination) { ApplyInheritedDacl(retained.SafeFileHandle, lease.Handles[^1], temporary, path); }
#if OPENBLADE_NATIVE_PACKAGE_TESTS
            RenamingForTests?.Invoke(temporary);
#endif
            // Publish the verified object itself while its handle and the
            // containing directory are retained. Only a caller that passes
            // replace (a current or selection pointer, or a handback
            // resolution) may replace an existing name.
            PublishByHandle(retained.SafeFileHandle, temporary, path, replace);
            created = false;
            AtBoundary(NativeFileBoundary.Renamed);
#if OPENBLADE_NATIVE_PACKAGE_TESTS
            PublishedForTests?.Invoke(path);
#endif
        }
        catch (Exception failure)
        {
            // A rename whose outcome is unknown may still complete, so its
            // file is left as it is.
            if (created && failure is not PublicationOutcomeUnknownException)
            {
                try { DeleteUnpublished(temporary); }
                catch (Exception cleanupFailure) { throw new AggregateException(failure, cleanupFailure); }
            }
            throw;
        }
    }

    // Renames the verified file by its handle, within PublicationOplockWait.
    // The rename breaks any batch or handle-caching oplock on the file or on
    // the record it replaces, and waits until the holder acknowledges. A
    // standard user can take one on any entry it can open, even for its
    // attributes only, which its read access to a public record, or its list
    // access to the folder, grants, and which no share mode refuses: so
    // neither Publish's own handles nor its sharing can keep a holder out, and
    // a holder that never acknowledges would stall Setup with no bound
    // (#1036). A rename still waiting at the bound is cancelled
    // (WithinPublicationWait). A cancelled rename has not happened: the file
    // is still at its unpublished name and the record it would replace is
    // unchanged, which the file's final path confirms, and Publish fails as an
    // unacknowledged break (742), which is contention. A rename whose outcome
    // cannot be confirmed fails as unknown and keeps its file.
    private static void PublishByHandle(SafeFileHandle handle, string temporary, string destination, bool replace)
    {
        int error = WithinPublicationWait(() => RenameByHandle(handle, destination, replace), destination);
        if (error == 0) { return; }
        if (error == OperationAborted)
        {
            string? at = FinalPath(handle);
            if (string.Equals(at, @"\\?\" + destination, StringComparison.OrdinalIgnoreCase)) { return; }
            if (!string.Equals(at, @"\\?\" + temporary, StringComparison.OrdinalIgnoreCase))
            { throw new PublicationOutcomeUnknownException(destination); }
            throw new IOException("The record was not published because a holder did not acknowledge an oplock break in time: " + destination,
                new Win32Exception(NativeCustodyAdmission.OplockBreakInProgress));
        }
        throw new IOException("The verified candidate record could not be published.", new Win32Exception(error));
    }

    // Runs one synchronous call that can wait for an oplock break, and returns
    // its Win32 error, or 0. The call runs on its own thread, and one still
    // running at PublicationOplockWait is cancelled with CancelSynchronousIo,
    // so it returns OperationAborted. A cancellation that arrives before the
    // call starts to wait finds nothing to cancel, so it is repeated until the
    // call returns. One that has not returned after CancellationBound
    // has an unknown outcome: it is left running, and its path is reported.
    // An exception from the call is rethrown to the caller, never left to end
    // the process on the worker thread.
    private static int WithinPublicationWait(Func<int> call, string path)
    {
        int error = 0;
        nint thread = 0;
        Exception? failure = null;
        using var ready = new ManualResetEventSlim();
        var worker = new Thread(() =>
        {
            // CancelSynchronousIo needs a real handle to the waiting thread.
            thread = OpenThread(ThreadTerminate, false, GetCurrentThreadId());
            if (thread == 0) { error = Marshal.GetLastPInvokeError(); }
            ready.Set();
            if (thread == 0) { return; }
            try { error = call(); }
            catch (Exception exception) { failure = exception; }
        })
        { IsBackground = true, Name = "OpenBlade native record publication" };
        worker.Start();
        ready.Wait();
        if (thread == 0)
        {
            worker.Join();
            throw new IOException("The native epoch record could not be changed: " + path, new Win32Exception(error));
        }
        try
        {
            if (!worker.Join(PublicationWait))
            {
                var clock = System.Diagnostics.Stopwatch.StartNew();
                do { _ = CancelSynchronousIo(thread); }
                while (!worker.Join(CancellationRetry) && clock.Elapsed < CancellationBound);
                if (worker.IsAlive) { throw new PublicationOutcomeUnknownException(path); }
            }
        }
        finally { CloseHandle(thread); }
        if (failure is not null) { System.Runtime.ExceptionServices.ExceptionDispatchInfo.Throw(failure); }
        return error;
    }

    // Returns 0, or the Win32 error of the rename.
    private static int RenameByHandle(SafeFileHandle handle, string destination, bool replace)
    {
        // SDK FILE_INFO_BY_HANDLE_CLASS.FileRenameInfoEx, FILE_RENAME_INFO.Flags.
        // POSIX replacement permits the old delete-sharing reader to keep its
        // object while fresh opens select the new generation. No retry/fallback.
        const int fileRenameInfoEx = 22;
        const int replaceIfExistsAndPosixSemantics = 0x1 | 0x2;
        int nameOffset = (int)Marshal.OffsetOf<RenameInformation>(nameof(RenameInformation.FileName));
        int lengthOffset = (int)Marshal.OffsetOf<RenameInformation>(nameof(RenameInformation.FileNameLength));
        byte[] name = Encoding.Unicode.GetBytes(destination + '\0');
        int size = nameOffset + name.Length;
        nint information = Marshal.AllocHGlobal(size);
        try
        {
            // Initialize Flags and zero RootDirectory. The exact absolute
            // destination is below the directory lease held by Publish.
            Marshal.Copy(new byte[nameOffset], 0, information, nameOffset);
            Marshal.WriteInt32(information, replace ? replaceIfExistsAndPosixSemantics : 0);
            Marshal.WriteInt32(information, lengthOffset, name.Length - sizeof(char));
            Marshal.Copy(name, 0, information + nameOffset, name.Length);
            return SetFileInformationByHandle(handle, fileRenameInfoEx, information, (uint)size) ? 0 : Marshal.GetLastPInvokeError();
        }
        finally
        {
            Marshal.FreeHGlobal(information);
        }
    }

    // A publication rename, its cleanup's delete, or a bounded DACL write
    // (a staged record's or the legacy writer lock's) that neither completed
    // nor was confirmed cancelled. It may still complete later, so Publish
    // leaves its file as it is, and a lock left legacy is moved by a rerun.
    private sealed class PublicationOutcomeUnknownException(string path)
        : IOException("A native record change was interrupted and its outcome is unknown; it may still complete: " + path);

    internal static void RequireAbsent(string path)
    {
        try { _ = File.GetAttributes(path); }
        catch (FileNotFoundException) { return; }
        throw new IOException("Native epoch storage already contains the fixed name.");
    }

    internal static void RequireExact(FileStream stream, byte[] expected)
    {
        if (expected.Length is < 1 or > MaximumRecordBytes || stream.Length != expected.Length)
        {
            throw new InvalidDataException("Native epoch length differs from the issued record.");
        }
        Span<byte> bytes = stackalloc byte[expected.Length];
        stream.ReadExactly(bytes);
        if (!bytes.SequenceEqual(expected))
        {
            throw new InvalidDataException("Native epoch differs from the issued record.");
        }
    }

    internal static byte[] ReadBounded(FileStream stream, int maximumBytes = MaximumRecordBytes)
    {
        if (stream.Length < 1 || stream.Length > maximumBytes)
        {
            throw new InvalidDataException("The protected candidate record has an invalid size.");
        }
        byte[] bytes = new byte[(int)stream.Length];
        stream.ReadExactly(bytes);
        return bytes;
    }

    private bool IsInRoot(string path) =>
        path == Root || path.StartsWith(Root + Path.DirectorySeparatorChar, StringComparison.Ordinal);

    private void RequireInRoot(string path)
    {
        if (path.Length >= PathCapacity - 4 || !IsInRoot(path)
            || path != Path.GetFullPath(path) || path.AsSpan(2).Contains(':') || path.Contains('/'))
        {
            throw new UnauthorizedAccessException("The native epoch path is outside its exact scratch tree.");
        }
    }

    // metadataAccess, when set, replaces the data access with exactly those
    // rights, which must not include data or delete access: the open then
    // takes no part in share accounting, so it shares everything.
    // No open waits without a bound for another handle's oplock break (see
    // CreateFile). An open whose requested rights are all oplock-independent
    // keeps a handle that starts a break, since it can use it without the
    // break. Any other open can read or delete only once the holder
    // acknowledges, so it waits for that at most OplockBreakWait
    // (AwaitOplockBreak). A holder that does not acknowledge in time makes
    // it contention, and like a held entry it is retried only when trusted.
    private static SafeFileHandle OpenChecked(string path, bool directory, WindowsNativeEpochFiles? scope,
        bool delete = false, bool mutable = false, bool exclusive = false, bool privateCustody = false, bool legacyCustody = false,
        uint metadataAccess = 0, bool writeDac = false, bool alongsideWriter = false)
    {
        if ((metadataAccess & ~OplockIndependentAccess) != 0)
        { throw new ArgumentException("Metadata access may request only descriptor and attribute rights.", nameof(metadataAccess)); }
        uint access = metadataAccess != 0 ? metadataAccess : directory ? ListDirectory | ReadControl : GenericRead;
        if (delete) { access |= DeleteAccess; }
        if (writeDac) { access |= WriteDac; }
        // alongsideWriter: WriteHeldEvidence's own writer is still open, so
        // this read must share write; it is closed before Begin returns.
        FileShare share = metadataAccess != 0 ? FileShare.ReadWrite | FileShare.Delete
            : exclusive ? FileShare.None : directory || alongsideWriter ? FileShare.ReadWrite : mutable ? FileShare.Read | FileShare.Delete : FileShare.Read;
        SafeFileHandle handle = CreateFile(path, access, share, directory, out int error, out bool breaking);
        try
        {
            if (handle.IsInvalid)
            {
                // Admission retries a sharing or lock violation. Only an entry
                // this scope trusts may be retried, so an untrusted owner
                // cannot turn its refusal into contention by holding it open.
                if (scope is not null && error is NativeCustodyAdmission.SharingViolation or NativeCustodyAdmission.LockViolation)
                { scope.RequireTrustedWhileHeld(path, directory, privateCustody, legacyCustody); }
                throw new IOException("The native epoch path could not be retained: " + path, new Win32Exception(error));
            }
            RequireExactEntry(handle, path, directory);
            if (breaking && (access & ~OplockIndependentAccess) != 0 && !AwaitOplockBreak(handle, path, directory))
            {
                // Reading the descriptor does not wait for the break.
                scope?.VerifyHeld(handle, directory, path, privateCustody, legacyCustody);
                throw new IOException("The native epoch path could not be retained: " + path,
                    new Win32Exception(NativeCustodyAdmission.OplockBreakInProgress));
            }
            scope?.VerifyAccess(handle, directory, path, privateCustody, legacyCustody);
            return handle;
        }
        catch
        {
            handle.Dispose();
            throw;
        }
    }

    private static void RequireExactEntry(SafeFileHandle handle, string path, bool directory)
    {
        const FileAttributes types = FileAttributes.Directory | FileAttributes.ReparsePoint;
        if (!GetFileInformationByHandle(handle, out FileInformation info)
            || (info.Attributes & types) != (directory ? FileAttributes.Directory : 0)
            || (!directory && info.Links != 1) || (info.IndexHigh | info.IndexLow) == 0
            || !string.Equals(FinalPath(handle), @"\\?\" + path, StringComparison.OrdinalIgnoreCase))
        {
            throw new IOException("Native epoch storage requires its exact non-reparse path and a single-link file.");
        }
    }

    // The handle's current normalized path, or null when it cannot be read.
    private static string? FinalPath(SafeFileHandle handle)
    {
        var finalPath = new StringBuilder(PathCapacity);
        uint length = GetFinalPathNameByHandleW(handle, finalPath, (uint)finalPath.Capacity, 0);
        return length == 0 || length >= finalPath.Capacity ? null : finalPath.ToString();
    }

    // Opens an existing entry as CreateFileW would, returning the Win32 error
    // for an invalid handle, except that it never waits for an oplock break.
    // An open that conflicts with another handle's oplock normally waits until
    // its holder acknowledges the break, and a standard user who can open an
    // entry can take an oplock on it and never acknowledge. Attribute access
    // does not avoid this: READ_CONTROL and WRITE_DAC break a batch oplock, and
    // a directory pin that a share-none holder refuses first breaks the
    // holder's handle-caching oplock. FILE_COMPLETE_IF_OPLOCKED returns at
    // once instead: a share conflict fails as a sharing violation, and an open
    // that starts a break succeeds as STATUS_OPLOCK_BREAK_IN_PROGRESS, which
    // sets breaking. Reading or deleting through that handle would still wait.
    // An asynchronous handle (synchronous false) serves AwaitOplockBreak's
    // bounded request.
    private static SafeFileHandle CreateFile(string path, uint access, FileShare share, bool directory, out int error, out bool breaking,
        bool synchronous = true) => CreateFile(path, access, share, directory, out error, out breaking, out _, synchronous);

    // status is the NT status, which tells some failures apart that share one
    // Win32 error.
    private static SafeFileHandle CreateFile(string path, uint access, FileShare share, bool directory, out int error, out bool breaking,
        out int status, bool synchronous = true)
    {
        const uint caseInsensitive = 0x40, fileOpen = 1;
        const uint nonDirectoryFile = 0x40, synchronousNonAlert = 0x20, completeIfOplocked = 0x100;
        const uint backupIntent = 0x4000, reparsePoint = 0x200000;
        const int oplockBreakInProgress = 0x108;
        string name = @"\??\" + path;
        nint buffer = Marshal.StringToHGlobalUni(name);
        try
        {
            var unicode = new UnicodeString { Length = checked((ushort)(name.Length * sizeof(char))), MaximumLength = checked((ushort)(name.Length * sizeof(char))), Buffer = buffer };
            nint objectName = Marshal.AllocHGlobal(Marshal.SizeOf<UnicodeString>());
            try
            {
                Marshal.StructureToPtr(unicode, objectName, false);
                var attributes = new ObjectAttributes { Length = Marshal.SizeOf<ObjectAttributes>(), ObjectName = objectName, Attributes = caseInsensitive };
                // CreateFileW adds SYNCHRONIZE and FILE_READ_ATTRIBUTES, and
                // FILE_FLAG_BACKUP_SEMANTICS opens either kind of entry; the
                // caller checks which kind it got.
                status = NtCreateFile(out SafeFileHandle handle, access | Synchronize | ReadAttributes, ref attributes, out _, 0, 0, share, fileOpen,
                    (synchronous ? synchronousNonAlert : 0)
                    | reparsePoint | completeIfOplocked | (directory ? backupIntent : nonDirectoryFile), 0, 0);
                breaking = status == oplockBreakInProgress;
                if (status >= 0) { error = 0; return handle; }
                handle.Dispose();
                error = RtlNtStatusToDosError(status);
                return new SafeFileHandle(0, ownsHandle: false);
            }
            finally { Marshal.FreeHGlobal(objectName); }
        }
        finally { Marshal.FreeHGlobal(buffer); }
    }

    // Waits at most OplockBreakWait for the oplock break that opened started
    // to complete, and reports whether it did. FSCTL_OPLOCK_BREAK_NOTIFY is
    // the documented companion of FILE_COMPLETE_IF_OPLOCKED, but opened is
    // synchronous, so a request on it could not be bounded. The request runs
    // on an asynchronous probe of the same file instead, opened with only
    // FILE_READ_ATTRIBUTES and SYNCHRONIZE, which neither breaks an oplock nor
    // takes part in share accounting, and is cancelled at the bound. A probe
    // that reaches another file, or any failure, reports an unfinished break.
    private static bool AwaitOplockBreak(SafeFileHandle opened, string path, bool directory)
    {
        const uint oplockBreakNotify = 0x00090014;
        const int ioPending = 997;
        using SafeFileHandle probe = CreateFile(path, 0, FileShare.ReadWrite | FileShare.Delete, directory, out _, out _, synchronous: false);
        if (probe.IsInvalid || !GetFileInformationByHandle(opened, out FileInformation held) || !GetFileInformationByHandle(probe, out FileInformation probed)
            || held.Volume != probed.Volume || held.IndexHigh != probed.IndexHigh || held.IndexLow != probed.IndexLow)
        {
            return false;
        }
        using var completed = new ManualResetEvent(false);
        nint overlapped = Marshal.AllocHGlobal(Marshal.SizeOf<NativeOverlapped>());
        bool release = true;
        try
        {
            Marshal.StructureToPtr(new NativeOverlapped { EventHandle = completed.SafeWaitHandle.DangerousGetHandle() }, overlapped, false);
            if (DeviceIoControl(probe, oplockBreakNotify, 0, 0, 0, 0, 0, overlapped)) { return true; }
            if (Marshal.GetLastPInvokeError() != ioPending) { return false; }
            if (completed.WaitOne(OplockBreakWait)) { return GetOverlappedResult(probe, overlapped, out _, false); }
            CancelIoEx(probe, overlapped);
            // The kernel writes the request until it completes: if the
            // cancellation does not complete it in time, never free it.
            // Closing the event handle is safe, since the request holds the
            // object.
            release = completed.WaitOne(OplockBreakWait);
            return false;
        }
        finally
        {
            if (release) { Marshal.FreeHGlobal(overlapped); }
        }
    }

    // Publish's cleanup of its own unpublished file. Deleting it breaks a
    // holder's oplock and waits for the holder, as the rename does (#1036), so
    // this opens the file through CreateFile, which does not wait, and marks it
    // deleted through that handle within PublicationOplockWait
    // (WithinPublicationWait). With POSIX semantics its name goes at once,
    // even while another handle still holds the file. Delete-on-close is not
    // used: closing a handle with it set waits for an attribute-only holder's
    // read and handle-caching oplock. A holder that does not acknowledge in
    // time, or a share conflict, leaves the file, as a power loss would; an
    // unpublished staging file grants nothing.
    private static void DeleteUnpublished(string path)
    {
        using SafeFileHandle handle = CreateFile(path, DeleteAccess, FileShare.ReadWrite | FileShare.Delete, directory: false,
            out int error, out _);
        if (handle.IsInvalid)
        {
            throw new IOException("The unpublished native epoch record could not be removed: " + path, new Win32Exception(error));
        }
        int result = WithinPublicationWait(() => MarkDeleted(handle), path);
        if (result == 0 || result == OperationAborted && DeletePending(handle)) { return; }
        if (result == OperationAborted)
        {
            throw new IOException("The unpublished native epoch record was kept because a holder did not acknowledge an oplock break in time: " + path,
                new Win32Exception(NativeCustodyAdmission.OplockBreakInProgress));
        }
        throw new IOException("The unpublished native epoch record could not be removed: " + path, new Win32Exception(result));
    }

    // Returns 0, or the Win32 error of marking the file deleted.
    private static int MarkDeleted(SafeFileHandle handle)
    {
        // SDK FILE_INFO_BY_HANDLE_CLASS.FileDispositionInfoEx and
        // FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS.
        const int fileDispositionInfoEx = 21;
        uint flags = 0x1 | 0x2;
        return SetFileInformationByHandle(handle, fileDispositionInfoEx, ref flags, sizeof(uint)) ? 0 : Marshal.GetLastPInvokeError();
    }

    // Whether the file is marked deleted, read through its handle.
    private static bool DeletePending(SafeFileHandle handle) =>
        GetFileInformationByHandleEx(handle, 1, out StandardInformation information, (uint)Marshal.SizeOf<StandardInformation>())
        && information.DeletePending != 0;

    // Reads a held entry's own descriptor (a reparse point's, never its
    // target's) through an attribute-only handle, which no share mode denies
    // and which does not wait for an oplock break, and applies the same owner
    // and DACL check as a successful open. Returns only for a trusted entry;
    // an untrusted entry, or one whose descriptor cannot be read, refuses as
    // untrusted, naming the path. Neither refusal carries the sharing
    // violation, so admission never retries it.
    private void RequireTrustedWhileHeld(string path, bool directory, bool privateCustody, bool legacyCustody)
    {
        using SafeFileHandle probe = CreateFile(path, AttributeAccess, FileShare.ReadWrite | FileShare.Delete, directory, out int error, out _);
        if (probe.IsInvalid)
        {
            throw new UnauthorizedAccessException("The held native epoch path could not be verified: " + path + " (Win32 error "
                + error.ToString(System.Globalization.CultureInfo.InvariantCulture) + ")");
        }
        VerifyHeld(probe, directory, path, privateCustody, legacyCustody);
    }

    // The owner and DACL check of a held entry, through a handle that does not
    // wait for its holder.
    private void VerifyHeld(SafeFileHandle handle, bool directory, string path, bool privateCustody, bool legacyCustody)
    {
        try { VerifyAccess(handle, directory, path, privateCustody, legacyCustody); }
        catch (UnauthorizedAccessException refusal)
        { throw new UnauthorizedAccessException("The held native epoch path is untrusted: " + path, refusal); }
    }

    private FileStream CreatePublicationFile(string path, bool privateCustody)
    {
        if (!privateCustody) { return new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None, 4096, WriteThrough); }
        return new FileInfo(path).Create(FileMode.CreateNew, FileSystemRights.FullControl, FileShare.None, 4096, WriteThrough,
            PrivateFileSecurity(owner));
    }

    // The private custody recipe AcceptsPrivateCustody admits: a protected DACL
    // granting full control to exactly SYSTEM and Administrators (a fixture's
    // owner alone), and nothing to anyone else, so no other principal can open
    // the file at all.
    internal static FileSecurity PrivateFileSecurity(SecurityIdentifier? fixtureOwner)
    {
        var security = new FileSecurity();
        security.SetOwner(fixtureOwner ?? new SecurityIdentifier("S-1-5-32-544"));
        security.SetAccessRuleProtection(isProtected: true, preserveInheritance: false);
        foreach (var principal in fixtureOwner is null
            ? new[] { new SecurityIdentifier("S-1-5-18"), new SecurityIdentifier("S-1-5-32-544") } : new[] { fixtureOwner })
        { security.AddAccessRule(new FileSystemAccessRule(principal, FileSystemRights.FullControl, AccessControlType.Allow)); }
        return security;
    }

    // The private directory recipe: protected, owned by Administrators (a
    // fixture's owner), with full control, inherited by every entry, to
    // exactly SYSTEM and Administrators (the fixture's owner alone). It is the
    // recipe Setup applies to its machine-data folder.
    internal static DirectorySecurity PrivateDirectorySecurity(SecurityIdentifier? fixtureOwner)
    {
        var security = new DirectorySecurity();
        security.SetOwner(fixtureOwner ?? new SecurityIdentifier("S-1-5-32-544"));
        security.SetAccessRuleProtection(isProtected: true, preserveInheritance: false);
        foreach (var principal in fixtureOwner is null
            ? new[] { new SecurityIdentifier("S-1-5-18"), new SecurityIdentifier("S-1-5-32-544") } : new[] { fixtureOwner })
        {
            security.AddAccessRule(new FileSystemAccessRule(principal, FileSystemRights.FullControl,
                InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit, PropagationFlags.None, AccessControlType.Allow));
        }
        return security;
    }

    // Whether a staging directory has exactly the private recipe, so that no
    // other principal can list it or open anything staged in it. A standard
    // user who cannot list a folder is refused even an attribute-only open of
    // an entry its own DACL does not grant, so nobody else can hold a staged
    // file. Setup's machine-data protection applies this same recipe.
    internal static bool AcceptsPrivateStaging(RawSecurityDescriptor descriptor, SecurityIdentifier? fixtureOwner = null)
    {
        if (!descriptor.ControlFlags.HasFlag(ControlFlags.DiscretionaryAclProtected) || descriptor.DiscretionaryAcl is not { } acl) { return false; }
        string[] principals = fixtureOwner is null ? ["S-1-5-18", "S-1-5-32-544"] : [fixtureOwner.Value];
        if (!(fixtureOwner is null ? descriptor.Owner?.Value is "S-1-5-18" or "S-1-5-32-544" : descriptor.Owner == fixtureOwner)
            || acl.Count != principals.Length) { return false; }
        var seen = new HashSet<string>(StringComparer.Ordinal);
        foreach (GenericAce entry in acl)
        {
            if (entry is not CommonAce ace || ace.IsCallback || ace.AceFlags != (AceFlags.ContainerInherit | AceFlags.ObjectInherit)
                || ace.AceQualifier != AceQualifier.AccessAllowed || ace.AccessMask != (int)FileSystemRights.FullControl
                || !principals.Contains(ace.SecurityIdentifier.Value, StringComparer.Ordinal) || !seen.Add(ace.SecurityIdentifier.Value)) { return false; }
        }
        return seen.Count == principals.Length;
    }

    // Pins the staging directory for one publication, first creating it with
    // the private recipe if it is absent; its parent must exist. The leaf is
    // held with list access, denying delete sharing, so nobody can move it
    // while the file is staged, and its exact path, owner, DACL and volume
    // are checked through that handle: a directory made or changed by anyone
    // else is refused, and the rename into place stays on one volume.
    private DirectoryLease RetainStaging(DirectoryLease destination) => RetainPrivateFolder(Staging!, destination);

    // The folder for the epoch folders Setup moves out of the store. records is
    // a lease on the store.
    internal DirectoryLease RetainAbandoned(DirectoryLease records)
    {
        if (!IsPrivateFixture) { EnsureMachineData(); }
        return RetainPrivateFolder(Abandoned, records);
    }

    // A folder outside Root with the private recipe, on the volume of records so
    // that a rename between the two is one step. It is created when absent.
    private DirectoryLease RetainPrivateFolder(string folder, DirectoryLease records)
    {
        if (!IsPresentDirectory(folder))
        {
            string parent = Path.GetDirectoryName(folder)!;
            if (!IsPresentDirectory(parent))
            { throw new DirectoryNotFoundException("A private native folder requires its parent folder: " + parent); }
            // An entry made by anyone else in between is refused below.
            new DirectoryInfo(folder).Create(PrivateDirectorySecurity(owner));
        }
        var lease = new DirectoryLease();
        try
        {
            PinAncestors(Path.GetDirectoryName(folder)!, lease, null);
            SafeFileHandle leaf = OpenChecked(folder, directory: true, null);
            lease.Handles.Add(leaf);
            if (!AcceptsPrivateStaging(new RawSecurityDescriptor(new HandleSecurity(leaf, true).GetSecurityDescriptorBinaryForm(), 0), owner))
            { throw new UnauthorizedAccessException("The native folder is not private: " + folder); }
            if (!GetFileInformationByHandle(leaf, out FileInformation created)
                || !GetFileInformationByHandle(records.Handles[^1], out FileInformation target) || created.Volume != target.Volume)
            { throw new IOException("A private native folder must be on the volume of its records: " + folder); }
            return lease;
        }
        catch { lease.Dispose(); throw; }
    }

    // The DACL a file created in a folder with this descriptor inherits: each
    // ACE that applies to files, with only the inherited flag, in the order
    // the folder's DACL is read in (canonical for every native recipe).
    // Access decisions match a file created in place; the stored inherited
    // flags and the auto-inherited control bit can differ, which no reader
    // checks. Every native folder recipe uses plain allow ACEs for
    // fixed principals with specific rights. Anything whose inheritance
    // would differ from a copy (a callback or object ACE, generic rights, or a
    // creator or owner-rights principal) refuses rather than be approximated.
    internal static RawAcl InheritedFileDacl(RawSecurityDescriptor folder)
    {
        if (folder.DiscretionaryAcl is not { } source)
        { throw new UnauthorizedAccessException("The native record folder has no DACL to inherit."); }
        var acl = new RawAcl(source.Revision, source.Count);
        foreach (GenericAce entry in source)
        {
            if (entry is not CommonAce ace || ace.IsCallback || ace.AceQualifier is not (AceQualifier.AccessAllowed or AceQualifier.AccessDenied))
            { throw new UnauthorizedAccessException("The native record folder's DACL cannot be inherited exactly."); }
            if ((ace.AceFlags & AceFlags.ObjectInherit) == 0) { continue; }
            if ((ace.AccessMask & unchecked((int)0xF0000000)) != 0 || ace.SecurityIdentifier.Value.StartsWith("S-1-3-", StringComparison.Ordinal))
            { throw new UnauthorizedAccessException("The native record folder's DACL cannot be inherited exactly."); }
            acl.InsertAce(acl.Count, new CommonAce(AceFlags.Inherited, ace.AceQualifier, ace.AccessMask, ace.SecurityIdentifier, false, null));
        }
        if (acl.Count == 0) { throw new UnauthorizedAccessException("The native record folder grants its files nothing to inherit."); }
        return acl;
    }

    // Writes the staged file's DACL as its record folder would have given it
    // (InheritedFileDacl), through its handle, and reads it back. The write is
    // NtSetSecurityObject's, which stores the inherited entries as given;
    // SetSecurityInfo would recompute them from the staging directory.
    // Changing a file's security breaks an oplock on it and waits for the
    // holder, as the rename does, so the write is bounded the same way
    // (WithinPublicationWait). Only a privileged principal can hold the file
    // before this write, while it has the staging directory's private DACL.
    internal static void ApplyInheritedDacl(SafeFileHandle file, SafeFileHandle folder, string path, string destination)
    {
        var parent = new RawSecurityDescriptor(new HandleSecurity(folder, true).GetSecurityDescriptorBinaryForm(), 0);
        RawAcl acl = InheritedFileDacl(parent);
        var descriptor = new RawSecurityDescriptor(ControlFlags.DiscretionaryAclPresent | ControlFlags.SelfRelative, null, null, null, acl);
        int error = SetDaclWithinBound(file, descriptor, path);
        if (error == OperationAborted)
        {
            throw new IOException("The record was not published because a holder did not acknowledge an oplock break in time: " + destination,
                new Win32Exception(NativeCustodyAdmission.OplockBreakInProgress));
        }
        if (error != 0)
        { throw new IOException("The staged native record's DACL could not be set: " + path, new Win32Exception(error)); }
        byte[] expected = new byte[acl.BinaryLength], actual;
        acl.GetBinaryForm(expected, 0);
        var applied = new RawSecurityDescriptor(new HandleSecurity(file, false).GetSecurityDescriptorBinaryForm(), 0).DiscretionaryAcl;
        actual = new byte[applied?.BinaryLength ?? 0];
        applied?.GetBinaryForm(actual, 0);
        if (!actual.AsSpan().SequenceEqual(expected))
        { throw new IOException("The staged native record's DACL could not be confirmed: " + path); }
    }

    // Writes a DACL through a handle with NtSetSecurityObject, which stores
    // the descriptor's entries and its protected control bit as given; it
    // drops the auto-inherited bit, which no reader checks. A security write
    // breaks an oplock on the file and waits for its holder, which a standard
    // user can take through an attribute-only open of any entry in a folder it
    // can list, so the write runs within PublicationOplockWait and returns
    // OperationAborted if a holder kept it
    // waiting there.
    private static int SetDaclWithinBound(SafeFileHandle file, RawSecurityDescriptor descriptor, string path)
    {
        const int daclSecurityInformation = 4;
        byte[] bytes = new byte[descriptor.BinaryLength];
        descriptor.GetBinaryForm(bytes, 0);
        return WithinPublicationWait(() =>
        {
            int status = NtSetSecurityObject(file, daclSecurityInformation, bytes);
            return status < 0 ? RtlNtStatusToDosError(status) : 0;
        }, path);
    }

    internal enum AdmissionLockDescriptor { Private, LegacyInherited, Unexpected }

    // Builds before #1022 created the native root's writer.lock with the root's
    // inherited DACL, whose Users read grant lets a standard user hold the lock
    // open and so hold admission. Only that exact inherited descriptor is
    // legacy: SYSTEM or Administrators owner, unprotected, and only the root's
    // three grants (a fixture root's owner grant), each inherited. Anything
    // else that is not the private recipe is unexpected.
    internal static AdmissionLockDescriptor ClassifyAdmissionLock(RawSecurityDescriptor descriptor, SecurityIdentifier? fixtureOwner = null)
    {
        if (AcceptsPrivateCustody(descriptor, fixtureOwner)) { return AdmissionLockDescriptor.Private; }
        const int usersReadExecute = (int)(FileSystemRights.ReadAndExecute | FileSystemRights.Synchronize);
        var expected = fixtureOwner is null
            ? new Dictionary<string, int>(StringComparer.Ordinal)
            { ["S-1-5-18"] = (int)FileSystemRights.FullControl, ["S-1-5-32-544"] = (int)FileSystemRights.FullControl, ["S-1-5-32-545"] = usersReadExecute }
            : new Dictionary<string, int>(StringComparer.Ordinal) { [fixtureOwner.Value] = (int)FileSystemRights.FullControl };
        bool trustedOwner = fixtureOwner is null ? descriptor.Owner?.Value is "S-1-5-18" or "S-1-5-32-544" : descriptor.Owner == fixtureOwner;
        if (!trustedOwner || descriptor.ControlFlags.HasFlag(ControlFlags.DiscretionaryAclProtected)
            || descriptor.DiscretionaryAcl is not { } acl || acl.Count != expected.Count) { return AdmissionLockDescriptor.Unexpected; }
        foreach (GenericAce entry in acl)
        {
            if (entry is not CommonAce ace || ace.IsCallback || ace.AceQualifier != AceQualifier.AccessAllowed || ace.AceFlags != AceFlags.Inherited
                || !expected.Remove(ace.SecurityIdentifier.Value, out int mask) || ace.AccessMask != mask) { return AdmissionLockDescriptor.Unexpected; }
        }
        return AdmissionLockDescriptor.LegacyInherited;
    }

    // Setup moves a legacy writer.lock to the private recipe in place, keeping
    // its owner. The handle requests no data access, so no share mode a user
    // holds the lock with can refuse it, and it is opened without waiting for
    // an oplock break. The DACL write then breaks a read-handle oplock that
    // the open left in place, which a user can take through an attribute-only
    // or read open, and waits for it; that write is bounded, and a holder
    // that never acknowledges fails the move as contention (742), which
    // leaves the legacy descriptor for a rerun. A handle the user opened
    // earlier keeps its access until it is closed, and while its oplock
    // break is unacknowledged a later AcquireWriter reports contention
    // instead of waiting; no new user open succeeds after the move. One DACL
    // write is the whole change, so an interruption leaves either descriptor
    // and a rerun finishes or skips it; no journal is needed, and every build
    // admits both descriptors, so a rolled-back Setup leaves nothing to undo.
    // A lock with any other descriptor refuses and is preserved.
    internal void ProtectLegacyWriterLock()
    {
        string path = Path.Combine(Root, "writer.lock");
        if (!Present(path)) { return; }
        using var lease = PinDirectory(Root);
        using SafeFileHandle handle = OpenChecked(path, directory: false, this, metadataAccess: AttributeAccess | WriteDac);
        var security = new HandleSecurity(handle, false);
        switch (ClassifyAdmissionLock(new RawSecurityDescriptor(security.GetSecurityDescriptorBinaryForm(), 0), owner))
        {
            case AdmissionLockDescriptor.Private: return;
            case AdmissionLockDescriptor.Unexpected:
                throw new UnauthorizedAccessException("The native writer lock has an unexpected owner or DACL; it was preserved: " + path);
        }
        var recipe = new RawSecurityDescriptor(PrivateFileSecurity(owner).GetSecurityDescriptorBinaryForm(), 0);
        int error = SetDaclWithinBound(handle, new RawSecurityDescriptor(ControlFlags.DiscretionaryAclPresent | ControlFlags.SelfRelative
            | ControlFlags.DiscretionaryAclProtected, null, null, null, recipe.DiscretionaryAcl), path);
        if (error == OperationAborted)
        {
            throw new IOException("The native writer lock was not moved to its private DACL because a holder did not acknowledge an oplock break in time: "
                + path, new Win32Exception(NativeCustodyAdmission.OplockBreakInProgress));
        }
        if (error != 0) { throw new IOException("The native writer lock's private DACL could not be set: " + path, new Win32Exception(error)); }
        if (ClassifyAdmissionLock(new RawSecurityDescriptor(new HandleSecurity(handle, false).GetSecurityDescriptorBinaryForm(), 0), owner)
            != AdmissionLockDescriptor.Private)
        { throw new IOException("The native writer lock's private DACL could not be confirmed: " + path); }
    }

    // Runtime and v2 cleanup require this exact private promise. Authenticated v1
    // cleanup separately retains the older no-unprivileged-mutation contract.
    internal static bool AcceptsPrivateCustody(RawSecurityDescriptor descriptor, SecurityIdentifier? fixtureOwner = null)
    {
        if (!descriptor.ControlFlags.HasFlag(ControlFlags.DiscretionaryAclProtected)
            || descriptor.DiscretionaryAcl is not { } acl) { return false; }
        string[] principals = fixtureOwner is null ? ["S-1-5-18", "S-1-5-32-544"] : [fixtureOwner.Value];
        if (!(fixtureOwner is null ? descriptor.Owner?.Value is "S-1-5-18" or "S-1-5-32-544" : descriptor.Owner == fixtureOwner)
            || acl.Count != principals.Length) { return false; }
        var seen = new HashSet<string>(StringComparer.Ordinal);
        foreach (GenericAce entry in acl)
        {
            if (entry is not CommonAce ace || ace.IsCallback || ace.AceFlags != AceFlags.None
                || ace.AceQualifier != AceQualifier.AccessAllowed || ace.AccessMask != (int)FileSystemRights.FullControl
                || !principals.Contains(ace.SecurityIdentifier.Value, StringComparer.Ordinal) || !seen.Add(ace.SecurityIdentifier.Value)) { return false; }
        }
        return seen.Count == principals.Length;
    }

    // V1 authenticates no-unprivileged-write, not an original private-only promise.
    // Cleanup retains the exact original descriptor and exclusive lock.
    internal static bool AcceptsLegacyCustody(RawSecurityDescriptor descriptor, SecurityIdentifier? fixtureOwner = null)
    {
        bool Trusted(SecurityIdentifier? sid) => fixtureOwner is null
            ? sid?.Value is "S-1-5-18" or "S-1-5-32-544" : sid == fixtureOwner;
        if (!Trusted(descriptor.Owner) || descriptor.DiscretionaryAcl is not { Count: >= 1 and <= 64 } acl) { return false; }
        const int readOnly = unchecked((int)0xA01200A9); // generic/file read+execute, READ_CONTROL, SYNCHRONIZE
        foreach (GenericAce entry in acl)
        {
            if (entry is not CommonAce ace || ace.IsCallback
                || ace.AceQualifier is not (AceQualifier.AccessAllowed or AceQualifier.AccessDenied)) { return false; }
            if (ace.AceQualifier == AceQualifier.AccessAllowed && (ace.AceFlags & AceFlags.InheritOnly) == 0
                && !Trusted(ace.SecurityIdentifier) && (ace.AccessMask & ~readOnly) != 0) { return false; }
        }
        return true;
    }

    // Product trust mode for an ordinary entry: a trusted owner and no write
    // access for any untrusted principal. Private-custody entries pass too.
    internal static void RequireProtectedEntry(RawSecurityDescriptor descriptor)
    {
        if (!IsTrustedPrincipal(descriptor.Owner) || descriptor.DiscretionaryAcl is null)
        { throw new UnauthorizedAccessException("Native epoch owner or DACL is untrusted."); }
        const int writes = 0x40000000 | 0x10000000 | 0x000D0156;
        foreach (GenericAce entry in descriptor.DiscretionaryAcl)
        {
            if (entry is not CommonAce ace || ace.IsCallback
                || ace.AceQualifier is not (AceQualifier.AccessAllowed or AceQualifier.AccessDenied))
            { throw new UnauthorizedAccessException("Unsupported native epoch ACL."); }
            if (ace.AceQualifier == AceQualifier.AccessAllowed && (ace.AceFlags & AceFlags.InheritOnly) == 0
                && (ace.AccessMask & writes) != 0 && !IsTrustedPrincipal(ace.SecurityIdentifier))
            { throw new UnauthorizedAccessException("Native epoch permits unprivileged mutation."); }
        }
    }

    private void VerifyAccess(SafeFileHandle handle, bool directory, string path, bool privateCustody, bool legacyCustody)
    {
        bool isRoot = path == Root;
        privateCustody |= Path.GetFileName(path) == "custody.lock";
        var descriptor = new RawSecurityDescriptor(
            new HandleSecurity(handle, directory).GetSecurityDescriptorBinaryForm(), 0);

        if (legacyCustody)
        {
            if (!AcceptsPrivateCustody(descriptor, owner) && !AcceptsLegacyCustody(descriptor, owner))
            { throw new UnauthorizedAccessException("Authenticated legacy cleanup custody permits untrusted mutation."); }
            return;
        }
        if (privateCustody)
        {
            if (!AcceptsPrivateCustody(descriptor, owner)) { throw new UnauthorizedAccessException("Native custody requires a protected private lock; legacy public locks are not adopted."); }
            return;
        }
        if (owner is null)
        {
            RequireProtectedEntry(descriptor);
            return;
        }
        if (descriptor.Owner != owner || descriptor.DiscretionaryAcl is not { Count: >= 1 and <= 2 } acl
            || (directory && acl.Count != 1)
            || (isRoot && !descriptor.ControlFlags.HasFlag(ControlFlags.DiscretionaryAclProtected)))
        { throw new UnauthorizedAccessException("Private native epoch fixture owner or DACL differs."); }
        AceFlags expected = directory ? AceFlags.ContainerInherit | AceFlags.ObjectInherit : AceFlags.None;
        AceFlags inheritedFlag = isRoot ? AceFlags.None : AceFlags.Inherited;
        foreach (GenericAce entry in acl)
        {
            if (entry is not CommonAce ace || ace.IsCallback || ace.AceQualifier != AceQualifier.AccessAllowed
                || ace.SecurityIdentifier != owner || ace.AccessMask != (int)FileSystemRights.FullControl
                || (ace.AceFlags & ~inheritedFlag) != expected
                || (acl.Count == 2 && acl[0].AceFlags == acl[1].AceFlags))
            { throw new UnauthorizedAccessException("Private native epoch fixture grants unexpected access."); }
        }
    }

    internal sealed class DirectoryLease : IDisposable
    {
        internal List<SafeFileHandle> Handles { get; } = [];

        public void Dispose()
        {
            for (int index = Handles.Count - 1; index >= 0; index--)
            {
                Handles[index].Dispose();
            }
        }
    }

    private sealed class HandleSecurity(SafeFileHandle handle, bool directory,
        AccessControlSections sections = AccessControlSections.Owner | AccessControlSections.Access) : ObjectSecurity<FileSystemRights>(
        directory, ResourceType.FileObject, handle, sections)
    {
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct FileInformation
    {
        internal FileAttributes Attributes;
        internal System.Runtime.InteropServices.ComTypes.FILETIME Created, Accessed, Written;
        internal uint Volume, SizeHigh, SizeLow, Links, IndexHigh, IndexLow;
    }

    // SDK FILE_STANDARD_INFO.
    [StructLayout(LayoutKind.Sequential)]
    private struct StandardInformation
    {
        internal long AllocationSize, EndOfFile;
        internal uint NumberOfLinks;
        internal byte DeletePending, Directory;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct RenameInformation
    {
        internal uint Flags;
        internal nint RootDirectory;
        internal uint FileNameLength;
        internal char FileName;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct UnicodeString
    {
        internal ushort Length, MaximumLength;
        internal nint Buffer;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct ObjectAttributes
    {
        internal int Length;
        internal nint RootDirectory, ObjectName;
        internal uint Attributes;
        internal nint SecurityDescriptor, SecurityQualityOfService;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct IoStatusBlock
    {
        internal nint Status, Information;
    }

    [DllImport("ntdll.dll", ExactSpelling = true)]
    private static extern int NtCreateFile(out SafeFileHandle handle, uint access, ref ObjectAttributes attributes, out IoStatusBlock status,
        nint allocationSize, uint fileAttributes, FileShare share, uint disposition, uint options, nint extendedAttributes, uint extendedAttributesLength);

    [DllImport("ntdll.dll", ExactSpelling = true)]
    private static extern int RtlNtStatusToDosError(int status);

    [DllImport("ntdll.dll", ExactSpelling = true)]
    private static extern int NtSetSecurityObject(SafeFileHandle handle, int information, byte[] descriptor);

    [DllImport("kernel32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetFileInformationByHandle(SafeFileHandle handle, out FileInformation info);

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetFileInformationByHandle(SafeFileHandle handle, int informationClass,
        ref byte information, uint size);

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetFileInformationByHandle(SafeFileHandle handle, int informationClass,
        nint information, uint size);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern uint GetFinalPathNameByHandleW(SafeFileHandle handle, StringBuilder path, uint capacity, uint flags);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern uint GetDriveTypeW(string root);

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool DeviceIoControl(SafeFileHandle handle, uint code, nint input, uint inputSize, nint output, uint outputSize,
        nint returned, nint overlapped);

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetOverlappedResult(SafeFileHandle handle, nint overlapped, out uint transferred,
        [MarshalAs(UnmanagedType.Bool)] bool wait);

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CancelIoEx(SafeFileHandle handle, nint overlapped);

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetFileInformationByHandle(SafeFileHandle handle, int informationClass, ref uint information, uint size);

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetFileInformationByHandleEx(SafeFileHandle handle, int informationClass, out StandardInformation information, uint size);

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CancelSynchronousIo(nint thread);

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    private static extern nint OpenThread(uint access, [MarshalAs(UnmanagedType.Bool)] bool inherit, uint threadId);

    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern uint GetCurrentThreadId();

    [DllImport("kernel32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseHandle(nint handle);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetVolumeInformationByHandleW(SafeFileHandle handle, StringBuilder? volumeName,
        uint volumeNameSize, out uint serial, out uint maxComponent, out uint flags, StringBuilder fileSystem, uint fileSystemSize);
}
