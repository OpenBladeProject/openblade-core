using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
using Microsoft.Win32.SafeHandles;
using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment.Tests;

// The Service renames each launch and drain into <epoch>\attempts and holds its
// custody there, so whoever can hold an entry of that folder can hold up a
// start or a stop. Setup makes it private; earlier builds let it inherit the
// access of the native root, which standard users can list.
public sealed partial class ManagedMailboxCorrectionTests
{
    // The folder as an earlier build made it: no protection and no entry of
    // its own.
    internal static void MakeListable(string attempts)
    {
        var folder = new DirectoryInfo(attempts);
        var security = folder.GetAccessControl(AccessControlSections.Access);
        security.SetAccessRuleProtection(isProtected: false, preserveInheritance: false);
        foreach (FileSystemAccessRule rule in security.GetAccessRules(includeExplicit: true, includeInherited: false, typeof(SecurityIdentifier))) { security.RemoveAccessRuleSpecific(rule); }
        folder.SetAccessControl(security);
        Assert.False(IsPrivate(attempts));
        Assert.All(folder.GetAccessControl().GetAccessRules(true, true, typeof(SecurityIdentifier)).Cast<FileSystemAccessRule>(), rule => Assert.True(rule.IsInherited));
    }

    internal static bool IsPrivate(string directory)
    {
        using var identity = WindowsIdentity.GetCurrent();
        return WindowsNativeEpochFiles.AcceptsPrivateStaging(new RawSecurityDescriptor(
            new DirectoryInfo(directory).GetAccessControl(AccessControlSections.Owner | AccessControlSections.Access).GetSecurityDescriptorBinaryForm(), 0), identity.User);
    }

    [Fact]
    public async Task OnlyTheAttemptsFolderOfAGenerationIsPrivate()
    {
        using var files = Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        using var epoch = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
        epoch.MarkStartupSubmitted();
        NativeRecoveryTests.AddAttempt(files, epoch.Record, 17, 1, true);
        string attempts = Path.Combine(epoch.GenerationDirectory, "attempts");
        Assert.True(IsPrivate(attempts));
        Assert.False(IsPrivate(epoch.GenerationDirectory));
        Assert.False(IsPrivate(Path.Combine(epoch.GenerationDirectory, "app")));
        // A record takes the access of its folder; the custody keeps its own.
        using var identity = WindowsIdentity.GetCurrent();
        foreach (string path in Directory.GetFiles(attempts))
        {
            if (Path.GetFileName(path) == "custody.lock")
            { Assert.True(WindowsNativeEpochFiles.AcceptsPrivateCustody(new RawSecurityDescriptor(FileDescriptor(path), 0), identity.User)); continue; }
            var rule = Assert.Single(new FileInfo(path).GetAccessControl().GetAccessRules(true, true, typeof(SecurityIdentifier)).Cast<FileSystemAccessRule>());
            Assert.True(rule.IsInherited);
            Assert.Equal(identity.User, rule.IdentityReference);
        }
    }

    // Real opens and oplocks of somebody who can list the native root, on what
    // the Service opens or renames while it starts and stops. The folder of an
    // earlier build shows what the private one is for.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task NobodyElseCanHoldAnEntryOfThePrivateAttemptsFolder(bool listable)
    {
        var files = Bootstrap();
        string root = files.Root;
        try
        {
            using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
            string generation, attempts;
            using (var epoch = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()))
            {
                epoch.MarkStartupSubmitted();
                NativeRecoveryTests.AddAttempt(files, epoch.Record, 17, 1, false);
                generation = epoch.GenerationDirectory; attempts = Path.Combine(generation, "attempts");
            }
            File.WriteAllBytes(Path.Combine(attempts, "attempt.pending"), [1]);
            if (listable) { MakeListable(attempts); }
            // What the product's native root grants Users.
            var shared = new DirectoryInfo(root).GetAccessControl(AccessControlSections.Access);
            shared.AddAccessRule(new FileSystemAccessRule(new SecurityIdentifier(WellKnownSidType.WorldSid, null), FileSystemRights.ReadAndExecute,
                InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit, PropagationFlags.None, AccessControlType.Allow));
            new DirectoryInfo(root).SetAccessControl(shared);
            Assert.Equal(!listable, IsPrivate(attempts));

            using var outsider = new Outsider();
            const uint accessDenied = 0xC0000022;
            foreach (string name in new[] { "origin.bin", @"attempts\custody.lock", @"attempts\launch-17-1.bin", @"attempts\attempt.pending" })
            {
                uint status = outsider.OpenAttributes(Path.Combine(generation, name), out var opened);
                using (opened)
                {
                    bool allowed = listable || !name.StartsWith("attempts", StringComparison.Ordinal);
                    Assert.Equal(allowed ? 0 : accessDenied, status);
                    if (allowed) { using var oplock = new AttributeOnlyOplock(opened, readHandle: true); Assert.False(oplock.BreakRequested); }
                }
            }
            // The folder itself can still be opened for its attributes. An
            // oplock on it does not hold up a publication in it.
            Assert.Equal(0u, outsider.OpenAttributes(attempts, out var folder));
            Exception? error;
            using (folder)
            using (new AttributeOnlyOplock(folder, readHandle: true))
            {
                error = HeldOpen(() =>
                {
                    File.Delete(Path.Combine(attempts, "attempt.pending"));
                    File.WriteAllBytes(Path.Combine(attempts, "attempt.pending"), [1]);
                    File.Move(Path.Combine(attempts, "attempt.pending"), Path.Combine(attempts, "launch-18-2.bin"));
                    new FileStream(Path.Combine(attempts, "custody.lock"), FileMode.Open, FileAccess.Read, FileShare.None).Dispose();
                });
            }
            Assert.Null(error);
        }
        finally { RemoveFixture(files, root); }
    }

    // This process's token with its own SID for denials only and without its
    // privileges: a caller that a private entry does not name, as any other
    // account is, without needing a second account.
    private sealed class Outsider : IDisposable
    {
        private const uint DisableMaxPrivilege = 1, ReadAttributes = 0x80, ShareAll = 7, OpenReparsePoint = 0x00200000;
        private readonly SafeAccessTokenHandle token;

        internal Outsider()
        {
            using var identity = WindowsIdentity.GetCurrent(TokenAccessLevels.Duplicate | TokenAccessLevels.Query | TokenAccessLevels.Impersonate | TokenAccessLevels.AssignPrimary);
            byte[] sid = new byte[identity.User!.BinaryLength];
            identity.User.GetBinaryForm(sid, 0);
            var pinned = GCHandle.Alloc(sid, GCHandleType.Pinned);
            try
            {
                var own = new SidAndAttributes { Sid = pinned.AddrOfPinnedObject() };
                Assert.True(CreateRestrictedToken(identity.AccessToken, DisableMaxPrivilege, 1, ref own, 0, 0, 0, 0, out token), Marshal.GetLastPInvokeErrorMessage());
            }
            finally { pinned.Free(); }
        }

        // An open for exactly the attributes, which CreateFile cannot ask for:
        // it adds SYNCHRONIZE, and list access on the folder does not grant that.
        internal uint OpenAttributes(string path, out SafeFileHandle opened)
        {
            var name = Marshal.StringToHGlobalUni(@"\??\" + path);
            var text = Marshal.AllocHGlobal(Marshal.SizeOf<UnicodeString>());
            try
            {
                ushort length = checked((ushort)((path.Length + 4) * 2));
                Marshal.StructureToPtr(new UnicodeString { Length = length, MaximumLength = length, Buffer = name }, text, false);
                var attributes = new ObjectAttributes { Length = Marshal.SizeOf<ObjectAttributes>(), ObjectName = text, Attributes = 0x40 };
                SafeFileHandle? handle = null;
                uint status = WindowsIdentity.RunImpersonated(token, () => NtOpenFile(out handle, ReadAttributes, ref attributes, out _, ShareAll, OpenReparsePoint));
                opened = handle!;
                return status;
            }
            finally { Marshal.FreeHGlobal(text); Marshal.FreeHGlobal(name); }
        }

        public void Dispose() => token.Dispose();

        [StructLayout(LayoutKind.Sequential)]
        private struct SidAndAttributes { internal nint Sid; internal uint Attributes; }
        [StructLayout(LayoutKind.Sequential)]
        private struct UnicodeString { internal ushort Length, MaximumLength; internal nint Buffer; }
        [StructLayout(LayoutKind.Sequential)]
        private struct ObjectAttributes { internal int Length; internal nint RootDirectory, ObjectName; internal uint Attributes; internal nint SecurityDescriptor, SecurityQualityOfService; }
        [StructLayout(LayoutKind.Sequential)]
        private struct IoStatusBlock { internal nint Status, Information; }

        [DllImport("advapi32.dll", ExactSpelling = true, SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool CreateRestrictedToken(SafeAccessTokenHandle existing, uint flags, uint disableCount, ref SidAndAttributes disable,
            uint deletePrivilegeCount, nint deletePrivileges, uint restrictCount, nint restrict, out SafeAccessTokenHandle restricted);
        [DllImport("ntdll.dll", ExactSpelling = true)]
        private static extern uint NtOpenFile(out SafeFileHandle handle, uint access, ref ObjectAttributes attributes, out IoStatusBlock status, uint share, uint options);
    }
}
