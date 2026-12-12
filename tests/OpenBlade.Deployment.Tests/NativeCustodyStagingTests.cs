using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
using Microsoft.Win32.SafeHandles;
using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment.Tests;

// Publish stages each record in a private directory that standard users
// cannot list, outside the record's folder, and renames it into place by
// handle (#1041). A user who could list the folder could hold a file staged
// there, and a file kept after a failed publication fenced admission until it
// was removed by hand. Private fixtures stage beside their root, as the
// product stages in its machine-data folder.
public sealed partial class ManagedMailboxCorrectionTests
{
    // The first-install case the issue reports: a holder of root.bin's staged
    // file fails the publication as contention and keeps the file, but in
    // staging. The root holds nothing, so once the holder closes, the retried
    // install publishes root.bin and initializes the owner store, whose exact
    // entry check refused a kept file before.
    [Fact]
    public void HeldStagedRootRecordLeavesTheNativeRootAdmissible()
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        AttributeOnlyOplock? holder = null;
        try
        {
            string path = Path.Combine(root, "root.bin");
            byte[] bytes = NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent");
            files.RenamingForTests = temporary => holder = new AttributeOnlyOplock(temporary, readHandle: true);
            Exception? error = HeldOpen(() => files.Publish(path, bytes));
            files.RenamingForTests = null;
            Assert.True(holder!.BreakRequested);
            var failures = Assert.IsType<AggregateException>(error).InnerExceptions;
            Assert.Equal("The record was not published because a holder did not acknowledge an oplock break in time: " + path, failures[0].Message);
            Assert.All(failures, failure => Assert.Equal(NativeCustodyAdmission.OplockBreakInProgress,
                Assert.IsType<Win32Exception>(failure.InnerException).NativeErrorCode));
            holder.Dispose();
            Assert.Empty(Directory.EnumerateFileSystemEntries(root));
            Assert.Single(Directory.EnumerateFiles(files.Staging!, "receipt-*.tmp"));

            files.Publish(path, bytes);
            files.EnsureOwnerStore();
            Assert.Equal(["owner", "root.bin", "writer.lock"],
                Directory.EnumerateFileSystemEntries(root).Select(Path.GetFileName).Order(StringComparer.Ordinal));
        }
        finally { holder?.Dispose(); RemoveFixture(files, root); }
    }

    // A held record still fails Begin as bounded contention and abandons its
    // preparation (#1062). On a first install, a retry with the same package
    // passes that preparation, since it stopped after package.bin and before
    // its frontier write, and keeps it byte for byte.
    [Fact]
    public async Task HeldRecordInBeginAbandonsAPreparationThatTheSamePackageSupersedes()
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        AttributeOnlyOplock? holder = null;
        try
        {
            using var package = await WindowsNativeEpochTests.Package(files);
            int publications = 0;
            // Begin's second publication is startup-owner.bin, after package.bin.
            files.RenamingForTests = temporary => { if (++publications == 2) { holder = new AttributeOnlyOplock(temporary, readHandle: true); } };
            Exception? error = HeldOpen(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()));
            files.RenamingForTests = null;
            Assert.True(holder!.BreakRequested);
            Exception failure = error is AggregateException aggregate ? aggregate.InnerExceptions[0] : error!;
            Assert.StartsWith("The record was not published because a holder did not acknowledge an oplock break in time: ", failure.Message);
            Assert.Equal(NativeCustodyAdmission.OplockBreakInProgress, Assert.IsType<Win32Exception>(failure.InnerException).NativeErrorCode);
            holder.Dispose();
            string abandoned = Directory.EnumerateDirectories(root).Single(p => Path.GetFileName(p) != "owner");
            Assert.True(File.Exists(Path.Combine(abandoned, "package.bin")));
            Assert.False(File.Exists(Path.Combine(abandoned, "startup-owner.bin")));
            var before = Directory.EnumerateFiles(abandoned, "*", SearchOption.AllDirectories).ToDictionary(path => path, File.ReadAllBytes);
            using (var retry = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()))
            { Assert.NotEqual(Path.GetFileName(abandoned), retry.Record.Epoch); }
            Assert.Equal(before.Keys.Order(StringComparer.Ordinal), Directory.EnumerateFiles(abandoned, "*", SearchOption.AllDirectories).Order(StringComparer.Ordinal));
            foreach (var (path, bytes) in before) { Assert.Equal(bytes, File.ReadAllBytes(path)); }
        }
        finally { holder?.Dispose(); RemoveFixture(files, root); }
    }

    // A hold on Begin's first publication, package.bin, also fails Begin as
    // bounded contention, but nothing in what it leaves names the package, so
    // the preparation stays fenced until explicit recovery (#1062).
    [Fact]
    public async Task HeldPackageRecordInBeginLeavesAPreparationThatStillFences()
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        AttributeOnlyOplock? holder = null;
        try
        {
            using var package = await WindowsNativeEpochTests.Package(files);
            int publications = 0;
            files.RenamingForTests = temporary => { if (++publications == 1) { holder = new AttributeOnlyOplock(temporary, readHandle: true); } };
            Exception? error = HeldOpen(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()));
            files.RenamingForTests = null;
            Assert.True(holder!.BreakRequested);
            Exception failure = error is AggregateException aggregate ? aggregate.InnerExceptions[0] : error!;
            Assert.StartsWith("The record was not published because a holder did not acknowledge an oplock break in time: ", failure.Message);
            holder.Dispose();
            string abandoned = Directory.EnumerateDirectories(root).Single(p => Path.GetFileName(p) != "owner");
            Assert.False(File.Exists(Path.Combine(abandoned, "package.bin")));
            Assert.True(File.Exists(Path.Combine(abandoned, "release.sig")));
            var before = Directory.EnumerateFiles(abandoned, "*", SearchOption.AllDirectories).ToDictionary(path => path, File.ReadAllBytes);
            Assert.Equal(NativeRecoveryReason.UnknownBootstrapHistory,
                Assert.Throws<NativeRecoveryException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid())).Reason);
            Assert.Null(files.ReadCurrent());
            Assert.Equal(before.Keys.Order(StringComparer.Ordinal), Directory.EnumerateFiles(abandoned, "*", SearchOption.AllDirectories).Order(StringComparer.Ordinal));
            foreach (var (path, bytes) in before) { Assert.Equal(bytes, File.ReadAllBytes(path)); }
        }
        finally { holder?.Dispose(); RemoveFixture(files, root); }
    }

    // Before its record's DACL is written, only a privileged principal can
    // open a staged file. Writing that DACL breaks such a holder's oplock as
    // the rename does, and is bounded the same way: the publication fails as
    // contention and the record folder is untouched.
    [Fact]
    public void UnacknowledgedOplockBeforeTheDaclWriteFailsThePublicationWithinTheBound()
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        AttributeOnlyOplock? holder = null;
        try
        {
            string path = Path.Combine(root, "record.bin");
            files.UnpublishedForTests = temporary => holder = new AttributeOnlyOplock(temporary, readHandle: true);
            var clock = System.Diagnostics.Stopwatch.StartNew();
            Exception? error = HeldOpen(() => files.Publish(path, NativeCanonical.Lines("OpenBlade.HeldEntryFixture.v1", "record")));
            TimeSpan elapsed = clock.Elapsed;
            files.UnpublishedForTests = null;
            Assert.True(holder!.BreakRequested);
            Assert.InRange(elapsed, 2 * WindowsNativeEpochFiles.PublicationOplockWait - TimeSpan.FromMilliseconds(100), TimeSpan.FromSeconds(5));
            var failures = Assert.IsType<AggregateException>(error).InnerExceptions;
            Assert.Equal("The record was not published because a holder did not acknowledge an oplock break in time: " + path, failures[0].Message);
            Assert.All(failures, failure => Assert.Equal(NativeCustodyAdmission.OplockBreakInProgress,
                Assert.IsType<Win32Exception>(failure.InnerException).NativeErrorCode));
            holder.Dispose();
            Assert.Empty(Directory.EnumerateFileSystemEntries(root));
        }
        finally { holder?.Dispose(); RemoveFixture(files, root); }
    }

    // A staged record arrives with exactly the access-control descriptor its
    // folder gives a file created in place, in the root and in an epoch folder
    // that inherits from it, and has it before the rename starts. A fixture's
    // folders all carry the same owner grant, so the staged file is first
    // given an explicit DACL that only Publish's DACL write replaces, and the
    // staging directory gains a Users entry until the rename: a record
    // published without that write, with the staging directory's entries, or
    // with the write after the rename differs. The directory's DACL is written
    // through its handle, which changes nothing inside it. A private custody
    // record keeps its own explicit recipe.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void StagedRecordHasTheDescriptorOfAFileMadeInItsFolder(bool epochFolder)
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        try
        {
            string folder = epochFolder ? Path.Combine(root, HeldEpoch) : root;
            Directory.CreateDirectory(folder);
            string inPlace = Path.Combine(folder, "in-place.bin");
            File.WriteAllBytes(inPlace, [1]);
            string path = Path.Combine(folder, "record.bin"), custody = Path.Combine(folder, "custody.bin");
            using var identity = WindowsIdentity.GetCurrent();
            // The first publication creates the staging directory.
            files.Publish(Path.Combine(folder, "first.bin"), NativeCanonical.Lines("OpenBlade.HeldEntryFixture.v1", "first"));
            const AceFlags inherit = AceFlags.ContainerInherit | AceFlags.ObjectInherit;
            var own = new CommonAce(inherit, AceQualifier.AccessAllowed, (int)FileSystemRights.FullControl, identity.User!, false, null);
            var users = new CommonAce(inherit, AceQualifier.AccessAllowed, (int)(FileSystemRights.ReadAndExecute | FileSystemRights.Synchronize),
                new SecurityIdentifier(WellKnownSidType.BuiltinUsersSid, null), false, null);
            byte[]? atRename = null;
            bool inPlaceAtRename = true;
            files.UnpublishedForTests = temporary =>
            {
                var staged = new FileInfo(temporary);
                var explicitOnly = new FileSecurity();
                explicitOnly.SetAccessRuleProtection(true, false);
                explicitOnly.AddAccessRule(new FileSystemAccessRule(identity.User!, FileSystemRights.FullControl, AccessControlType.Allow));
                staged.SetAccessControl(explicitOnly);
                SetDirectoryDacl(files.Staging!, own, users);
            };
            files.RenamingForTests = temporary =>
            {
                SetDirectoryDacl(files.Staging!, own);
                atRename = FileDescriptor(temporary);
                inPlaceAtRename = File.Exists(path);
            };
            files.Publish(path, NativeCanonical.Lines("OpenBlade.HeldEntryFixture.v1", "record"));
            files.UnpublishedForTests = null;
            files.RenamingForTests = null;
            files.PublishCustody(custody, NativeCanonical.Lines("OpenBlade.HeldEntryFixture.v1", "custody"));

            Assert.False(inPlaceAtRename);
            Assert.Equal(FileDescriptor(inPlace), atRename);
            Assert.Equal(FileDescriptor(inPlace), FileDescriptor(path));
            Assert.All(new FileInfo(path).GetAccessControl().GetAccessRules(true, true, typeof(SecurityIdentifier)).Cast<FileSystemAccessRule>(),
                rule => Assert.True(rule.IsInherited));
            Assert.True(WindowsNativeEpochFiles.AcceptsPrivateCustody(new RawSecurityDescriptor(FileDescriptor(custody), 0), identity.User));
            Assert.True(WindowsNativeEpochFiles.AcceptsPrivateStaging(new RawSecurityDescriptor(
                new DirectoryInfo(files.Staging!).GetAccessControl(AccessControlSections.Owner | AccessControlSections.Access).GetSecurityDescriptorBinaryForm(), 0),
                identity.User));
            Assert.Empty(Directory.EnumerateFileSystemEntries(files.Staging!));
        }
        finally { RemoveFixture(files, root); }
    }

    // The DACL write takes its entries from the folder it is given, not the
    // one the file sits in. Between two folders whose grants differ, as the
    // product's private staging directory and its Users-readable record
    // folders do, a moved file ends with the same access-control descriptor
    // as a file created in its new folder.
    [Fact]
    public void InheritedDaclComesFromTheRecordFolder()
    {
        using var identity = WindowsIdentity.GetCurrent();
        string run = Path.Combine(Path.GetTempPath(), "openblade-inherit-" + Guid.NewGuid().ToString("N"));
        string staging = Path.Combine(run, "staging"), records = Path.Combine(run, "records");
        try
        {
            DirectorySecurity Recipe(bool usersRead)
            {
                var security = new DirectorySecurity();
                security.SetAccessRuleProtection(true, false);
                const InheritanceFlags everything = InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit;
                security.AddAccessRule(new FileSystemAccessRule(identity.User!, FileSystemRights.FullControl, everything,
                    PropagationFlags.None, AccessControlType.Allow));
                if (usersRead)
                {
                    security.AddAccessRule(new FileSystemAccessRule(new SecurityIdentifier(WellKnownSidType.BuiltinUsersSid, null),
                        FileSystemRights.ReadAndExecute, everything, PropagationFlags.None, AccessControlType.Allow));
                }
                return security;
            }
            Directory.CreateDirectory(run);
            new DirectoryInfo(staging).Create(Recipe(usersRead: false));
            new DirectoryInfo(records).Create(Recipe(usersRead: true));
            string inPlace = Path.Combine(records, "in-place.bin"), staged = Path.Combine(staging, "staged.tmp"), record = Path.Combine(records, "record.bin");
            File.WriteAllBytes(inPlace, [1]);
            File.WriteAllBytes(staged, [1]);
            Assert.NotEqual(FileDescriptor(inPlace), FileDescriptor(staged));
            using (SafeFileHandle file = OpenForDescriptor(staged, directory: false))
            using (SafeFileHandle folder = OpenForDescriptor(records, directory: true))
            { WindowsNativeEpochFiles.ApplyInheritedDacl(file, folder, staged, record); }
            File.Move(staged, record);
            Assert.Equal(FileDescriptor(inPlace), FileDescriptor(record));
        }
        finally { try { Directory.Delete(run, recursive: true); } catch (IOException) { } catch (UnauthorizedAccessException) { } }
    }

    // Every later view of a store, and a reopened one, stages where the store
    // it came from does, so no view publishes beside its record.
    [Fact]
    public void ViewsOfAStoreStageWhereTheStoreDoes()
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        try
        {
            Assert.NotNull(files.Staging);
            using (var view = files.RetainView()) { Assert.Equal(files.Staging, view.Staging); }
            using (var view = files.RetainFixtureView()) { Assert.Equal(files.Staging, view.Staging); }
            using (var view = files.ReopenLater()()) { Assert.Equal(files.Staging, view.Staging); }
        }
        finally { RemoveFixture(files, root); }
    }

    // A staging directory that anyone else could list, as one a user made
    // first or widened would be, is refused before anything is staged.
    [Fact]
    public void ListableStagingDirectoryIsRefused()
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        try
        {
            files.Publish(Path.Combine(root, "first.bin"), NativeCanonical.Lines("OpenBlade.HeldEntryFixture.v1", "first"));
            var staging = new DirectoryInfo(files.Staging!);
            DirectorySecurity security = staging.GetAccessControl();
            security.AddAccessRule(new FileSystemAccessRule(new SecurityIdentifier(WellKnownSidType.BuiltinUsersSid, null),
                FileSystemRights.ListDirectory, AccessControlType.Allow));
            staging.SetAccessControl(security);

            string path = Path.Combine(root, "second.bin");
            var refusal = Assert.Throws<UnauthorizedAccessException>(() =>
                files.Publish(path, NativeCanonical.Lines("OpenBlade.HeldEntryFixture.v1", "second")));
            Assert.Equal("The native record staging directory is not private: " + files.Staging, refusal.Message);
            Assert.False(File.Exists(path));
            Assert.Empty(staging.EnumerateFileSystemInfos());
        }
        finally { RemoveFixture(files, root); }
    }

    // On the product root, a staged record gets the descriptor a file made in
    // the root (or an epoch folder) has: exactly the inherited public-root
    // descriptor that the writer-lock migration recognizes as made in place.
    [Fact]
    public void ProductRecordsInheritTheExactPublicRootDescriptor()
    {
        var root = new RawSecurityDescriptor(WindowsNativeEpochFiles.PublicRootSecurity().GetSecurityDescriptorBinaryForm(), 0);
        Assert.True(WindowsNativeEpochFiles.AcceptsPublicRoot(root));
        RawAcl acl = WindowsNativeEpochFiles.InheritedFileDacl(root);
        var file = new RawSecurityDescriptor(ControlFlags.DiscretionaryAclPresent | ControlFlags.SelfRelative,
            new SecurityIdentifier("S-1-5-32-544"), null, null, acl);
        Assert.Equal(WindowsNativeEpochFiles.AdmissionLockDescriptor.LegacyInherited, WindowsNativeEpochFiles.ClassifyAdmissionLock(file));

        var epochAcl = new RawAcl(root.DiscretionaryAcl!.Revision, root.DiscretionaryAcl.Count);
        foreach (CommonAce ace in root.DiscretionaryAcl)
        {
            epochAcl.InsertAce(epochAcl.Count, new CommonAce(AceFlags.Inherited | AceFlags.ContainerInherit | AceFlags.ObjectInherit,
                ace.AceQualifier, ace.AccessMask, ace.SecurityIdentifier, false, null));
        }
        var epoch = new RawSecurityDescriptor(ControlFlags.DiscretionaryAclPresent | ControlFlags.SelfRelative,
            new SecurityIdentifier("S-1-5-32-544"), null, null, epochAcl);
        Assert.Equal(Binary(acl), Binary(WindowsNativeEpochFiles.InheritedFileDacl(epoch)));
    }

    // Only entries that reach files are inherited; an entry whose inheritance
    // a copy cannot reproduce refuses instead of being approximated.
    [Theory]
    [InlineData("container-only", true)]
    [InlineData("generic", false)]
    [InlineData("creator-owner", false)]
    public void InheritedFileDaclCopiesOnlyEntriesItCanReproduce(string entry, bool accepted)
    {
        var system = new SecurityIdentifier("S-1-5-18");
        var acl = new RawAcl(GenericAcl.AclRevision, 2);
        acl.InsertAce(0, new CommonAce(AceFlags.ContainerInherit | AceFlags.ObjectInherit, AceQualifier.AccessAllowed,
            (int)FileSystemRights.FullControl, system, false, null));
        acl.InsertAce(1, entry switch
        {
            "container-only" => new CommonAce(AceFlags.ContainerInherit, AceQualifier.AccessAllowed,
                (int)FileSystemRights.ReadAndExecute, new SecurityIdentifier("S-1-5-32-545"), false, null),
            "generic" => new CommonAce(AceFlags.ObjectInherit | AceFlags.InheritOnly, AceQualifier.AccessAllowed,
                unchecked((int)0x80000000), new SecurityIdentifier("S-1-5-32-545"), false, null),
            _ => new CommonAce(AceFlags.ObjectInherit | AceFlags.InheritOnly, AceQualifier.AccessAllowed,
                (int)FileSystemRights.FullControl, new SecurityIdentifier("S-1-3-0"), false, null),
        });
        var folder = new RawSecurityDescriptor(ControlFlags.DiscretionaryAclPresent | ControlFlags.SelfRelative, system, null, null, acl);
        if (!accepted)
        {
            Assert.Throws<UnauthorizedAccessException>(() => WindowsNativeEpochFiles.InheritedFileDacl(folder));
            return;
        }
        RawAcl inherited = WindowsNativeEpochFiles.InheritedFileDacl(folder);
        var only = Assert.IsType<CommonAce>(Assert.Single(inherited.Cast<GenericAce>()));
        Assert.Equal(AceFlags.Inherited, only.AceFlags);
        Assert.Equal(system, only.SecurityIdentifier);
    }

    // The product stages in the installer-protected machine-data folder, on
    // the root's volume and outside the root, whose exact entry checks every
    // build applies; and the private recipe it creates there is one it admits.
    [Fact]
    public void ProductStagingIsPrivateMachineDataOutsideTheRoot()
    {
        string programData = Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData);
        Assert.Equal(Path.Combine(programData, "OpenBlade", "NativeStaging"), WindowsNativeEpochFiles.ProductStaging);
        Assert.False(WindowsNativeEpochFiles.ProductStaging.StartsWith(WindowsNativeEpochFiles.ProductRoot + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase));
        Assert.Equal(Path.GetPathRoot(WindowsNativeEpochFiles.ProductRoot), Path.GetPathRoot(WindowsNativeEpochFiles.ProductStaging));
        Assert.True(WindowsNativeEpochFiles.AcceptsPrivateStaging(new RawSecurityDescriptor(
            WindowsNativeEpochFiles.PrivateDirectorySecurity(null).GetSecurityDescriptorBinaryForm(), 0)));
        Assert.False(WindowsNativeEpochFiles.AcceptsPrivateStaging(new RawSecurityDescriptor(
            WindowsNativeEpochFiles.PublicRootSecurity().GetSecurityDescriptorBinaryForm(), 0)));
    }

    private static byte[] FileDescriptor(string path) => new FileInfo(path)
        .GetAccessControl(AccessControlSections.Owner | AccessControlSections.Group | AccessControlSections.Access).GetSecurityDescriptorBinaryForm();

    private static SafeFileHandle OpenForDescriptor(string path, bool directory)
    {
        const uint readControl = 0x00020000, writeDac = 0x00040000, openExisting = 3, backupSemantics = 0x02000000;
        SafeFileHandle handle = CreateFileForDescriptor(path, readControl | writeDac,
            FileShare.ReadWrite | FileShare.Delete, 0, openExisting, directory ? backupSemantics : 0, 0);
        if (handle.IsInvalid) { throw new Win32Exception(Marshal.GetLastPInvokeError(), path); }
        return handle;
    }

    // Replaces a directory's DACL through its handle with a protected one of
    // these entries. Unlike SetAccessControl, NtSetSecurityObject propagates
    // nothing to the directory's children.
    private static void SetDirectoryDacl(string directory, params CommonAce[] entries)
    {
        var acl = new RawAcl(GenericAcl.AclRevision, entries.Length);
        foreach (CommonAce entry in entries) { acl.InsertAce(acl.Count, entry); }
        var descriptor = new RawSecurityDescriptor(ControlFlags.DiscretionaryAclPresent | ControlFlags.SelfRelative
            | ControlFlags.DiscretionaryAclProtected, null, null, null, acl);
        byte[] bytes = new byte[descriptor.BinaryLength];
        descriptor.GetBinaryForm(bytes, 0);
        using SafeFileHandle handle = OpenForDescriptor(directory, directory: true);
        Assert.Equal(0, NtSetSecurityObjectForTests(handle, 4, bytes));
    }

    [DllImport("ntdll.dll", EntryPoint = "NtSetSecurityObject", ExactSpelling = true)]
    private static extern int NtSetSecurityObjectForTests(SafeFileHandle handle, int information, byte[] descriptor);

    [DllImport("kernel32.dll", EntryPoint = "CreateFileW", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    private static extern SafeFileHandle CreateFileForDescriptor(string path, uint access, FileShare share, nint security, uint creation, uint flags, nint template);

    private static byte[] Binary(RawAcl acl)
    {
        byte[] bytes = new byte[acl.BinaryLength];
        acl.GetBinaryForm(bytes, 0);
        return bytes;
    }
}
