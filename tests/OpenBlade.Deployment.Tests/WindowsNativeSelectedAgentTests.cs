using System.Runtime.Versioning;
using System.Security.AccessControl;
using System.Security.Principal;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// The Tray's reader over stores the real publisher wrote. Private filesystem
// only: no image is started.
[SupportedOSPlatform("windows")]
public sealed class WindowsNativeSelectedAgentTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    private const string ManagedService = "\"C:\\Program Files\\OpenBlade\\OpenBlade.Service.exe\"";

    [Theory]
    [InlineData(ManagedService)]
    [InlineData(null)]
    public void StoreWithoutASelectionLeavesTheManagedBackendActive(string? service)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        WindowsNativeEpochTests.SeedRoot(files);
        Assert.Null(Open(files, service));
    }

    [Fact]
    public async Task CommittedEpochNamesItsVerifiedAgentAndPackageVersion()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        string directory = Commit(files, package);
        using var agent = Assert.IsType<WindowsNativeSelectedAgent>(Open(files, ServiceOf(directory)));
        Assert.Equal(Path.Combine(directory, "app"), agent.AppDirectory);
        Assert.Equal(Path.Combine(directory, "app", "OpenBlade.SessionAgent.exe"), agent.AgentPath);
        Assert.Equal("65535.1.2.3+" + package.Release.Manifest.SourceRevision, agent.Version);
        agent.RequireCurrent();
        // Pinned: the verified image is the one that would start.
        Assert.Throws<IOException>(() => File.WriteAllBytes(agent.AgentPath, [1]));
        Assert.Throws<IOException>(() => File.Delete(agent.AgentPath));
        Assert.Throws<IOException>(() => Directory.Move(directory, directory + "-moved"));
    }

    // Each channel's managed product version. NativeRoles.Tests.ps1 derives them from what Publish.ps1 builds.
    [Theory]
    [InlineData("65535.1.2.0", "65535.1.2.0+", 40)]
    [InlineData("65535.1.2.3", "65535.1.2.3+", 40)]
    [InlineData("0.87.2.0", "0.87.2+", 40)]
    [InlineData("0.87.2.4", "0.87.2-nightly.4+", 8)]
    [InlineData("0.87.2.65535", "0.87.2-nightly.65535+", 8)]
    public void VersionMatchesTheManagedFilesOfTheSameBuild(string packaged, string stated, int digits)
    {
        using var store = new CommittedNativeStore();
        store.Commit(packaged);
        using var agent = store.Open()!;
        Assert.Equal(stated + CommittedNativeStore.Revision[..digits], agent.Version);
    }

    // The deployment broker and FirmwareSmoke answer for the Service too.
    [Fact]
    public async Task EveryRoleImageIsVerifiedAgainstTheSelectedPackageAndPinned()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        string directory = Commit(files, package);
        using var agent = Open(files, ServiceOf(directory))!;
        Assert.Equal([new("OpenBlade.Service.exe", package.Service.Size, package.Service.Sha256),
            new("OpenBlade.SessionAgent.exe", package.Agent.Size, package.Agent.Sha256)], agent.VerifyImages());
        Assert.Equal(NativeCanonical.Digest(package.Record), agent.PackageSha256);
        Assert.Throws<IOException>(() => File.WriteAllBytes(agent.ServicePath, [1]));
        Assert.Throws<IOException>(() => File.Delete(agent.ServicePath));
        agent.RequireCurrent();
    }

    // The Tray starts only the Agent, so opening the selection does not read
    // the Service image. VerifyImages does.
    [Theory]
    [InlineData("differs")]
    [InlineData("longer")]
    [InlineData("writable-by-users")]
    [InlineData("hard-link")]
    public async Task ChangedServiceImageIsRefusedByVerifyImages(string damage)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        string directory = Commit(files, package), service = ServiceOf(directory).Trim('"'), outside = files.Root + ".outside";
        switch (damage)
        {
            case "differs": Flip(service); break;
            case "longer": File.AppendAllText(service, "x"); break;
            case "writable-by-users": GrantUsersWrite(new FileInfo(service)); break;
            case "hard-link": Assert.True(CreateHardLinkW(outside, service, 0)); break;
        }
        try
        {
            using var agent = Open(files, ServiceOf(directory))!;
            var refusal = Record.Exception(() => agent.VerifyImages());
            Assert.True(refusal is IOException or InvalidDataException or UnauthorizedAccessException, refusal?.ToString() ?? "admitted");
        }
        finally { File.Delete(outside); }
    }

    // Each image is held to its own identity in the selection, not only to the
    // package record beside it.
    [Fact]
    public async Task ServiceOfAnotherIdentityIsRefusedByVerifyImages()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        string directory = Commit(files, package);
        foreach (string name in new[] { "origin.bin", "Committed.bin" }) { Rename(Path.Combine(directory, name)); }
        string current = Path.Combine(files.Root, "current.bin");
        Rename(Path.Combine(files.Root, WindowsNativeEpochTransaction.FrontierName(NativeEpochRecord.Parse(File.ReadAllBytes(current)))));
        Rename(current);
        using var agent = Open(files, ServiceOf(directory))!;
        Assert.Throws<InvalidDataException>(() => agent.VerifyImages());

        static void Rename(string path) => File.WriteAllBytes(path,
            (NativeEpochRecord.Parse(File.ReadAllBytes(path)) with { ServiceId = new string('9', 64) + "-service" }).Encode());
    }

    [Fact]
    public async Task EpochReplacedAfterResolutionIsRefusedWithoutBlockingItsPublisher()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        string directory = Commit(files, package);
        using var agent = Open(files, ServiceOf(directory))!;
        using var next = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
        Assert.Throws<IOException>(agent.RequireCurrent);
        next.CommitAfterBoundReadiness(new string('e', 64));
        Assert.Throws<IOException>(agent.RequireCurrent);
    }

    // Setup writes the frontier before it replaces the selection. A frontier
    // alone already means that a change started.
    [Fact]
    public async Task ChangeThatStoppedBeforeTheSelectionIsRefused()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        string directory = Commit(files, package);
        byte[] selected = files.ReadCurrent()!;
        using var agent = Open(files, ServiceOf(directory))!;
        Assert.Throws<InvalidOperationException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid(),
            testCrashBoundary: boundary =>
            {
                if (boundary == NativeEpochBoundary.FrontierWritten) { throw new InvalidOperationException("crash"); }
            }));
        Assert.Equal(selected, files.ReadCurrent());
        Assert.Throws<IOException>(agent.RequireCurrent);
        Assert.Throws<IOException>(() => Open(files, ServiceOf(directory)));
    }

    [Fact]
    public async Task SelectionReplacedDuringVerificationIsRefused()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        string directory = Commit(files, package);
        Assert.Throws<IOException>(() => WindowsNativeSelectedAgent.Open(files.RetainView(), () =>
        {
            Commit(files, package);
            return ServiceOf(directory);
        }));
    }

    [Fact]
    public async Task ProvisionalEpochIsRefusedForEveryServiceConfiguration()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        using var epoch = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
        foreach (string? service in new[] { $"\"{epoch.ServicePath}\"", ManagedService, null })
        {
            Assert.Equal("A native installation is in progress or was interrupted.",
                Assert.Throws<IOException>(() => Open(files, service)).Message);
        }
    }

    // Setup restores the managed service after a failure before native startup
    // and leaves the epoch Unresolved; a return to managed leaves it Retired.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task EndedSelectionIsManagedOnlyOnceTheServiceLeftTheStore(bool retired)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        string service;
        using (var epoch = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()))
        {
            service = $"\"{epoch.ServicePath}\"";
            if (retired) { epoch.CommitAfterBoundReadiness(new string('e', 64)); epoch.RetirePackageSelection(); }
            else { epoch.MarkUnresolved(); }
        }
        Assert.Null(Open(files, ManagedService));
        Assert.Null(Open(files, null));
        Assert.Throws<IOException>(() => Open(files, service));
        Assert.Throws<IOException>(() => Open(files, service.ToUpperInvariant()));
    }

    [Fact]
    public async Task CommittedEpochIsRefusedWhileTheServiceNamesAnotherBackend()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        string first = Commit(files, package), second = Commit(files, package);
        foreach (string? service in new[] { ManagedService, null, "", ServiceOf(first), ServiceOf(second).Trim('"'), ServiceOf(second) + " --argument" })
        { Assert.Throws<IOException>(() => Open(files, service)); }
        Open(files, ServiceOf(second))!.Dispose();
    }

    [Theory]
    [InlineData("current-malformed")]
    [InlineData("current-missing")]
    [InlineData("current-replayed")]
    [InlineData("frontier-missing")]
    [InlineData("phase-missing")]
    [InlineData("phase-differs")]
    [InlineData("retirement-started")]
    [InlineData("origin-differs")]
    [InlineData("package-differs")]
    [InlineData("roles-differ")]
    [InlineData("agent-differs")]
    [InlineData("agent-longer")]
    [InlineData("agent-missing")]
    [InlineData("extra-file")]
    [InlineData("agent-writable-by-users")]
    [InlineData("current-writable-by-users")]
    [InlineData("app-writable-by-users")]
    [InlineData("app-junction")]
    [InlineData("epoch-junction")]
    [InlineData("agent-hard-link")]
    public async Task DamagedOrUntrustedSelectionStartsNeitherAgent(string damage)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        string directory;
        byte[] provisional;
        using (var epoch = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()))
        {
            directory = epoch.GenerationDirectory;
            provisional = files.ReadCurrent()!;
            epoch.CommitAfterBoundReadiness(new string('e', 64));
        }
        Open(files, ServiceOf(directory))!.Dispose();
        string current = Path.Combine(files.Root, "current.bin"), app = Path.Combine(directory, "app");
        string agent = Path.Combine(app, "OpenBlade.SessionAgent.exe"), outside = files.Root + ".outside";
        var committed = NativeEpochRecord.Parse(File.ReadAllBytes(current));
        switch (damage)
        {
            case "current-malformed": files.PublishCurrent("selected\n"u8.ToArray()); break;
            case "current-missing": File.Delete(current); break;
            case "current-replayed": files.PublishCurrent(provisional); break;
            case "frontier-missing": File.Delete(Path.Combine(files.Root, WindowsNativeEpochTransaction.FrontierName(committed))); break;
            case "phase-missing": File.Delete(Path.Combine(directory, "Committed.bin")); break;
            case "phase-differs": File.WriteAllBytes(Path.Combine(directory, "Committed.bin"), (committed with { Readiness = new string('d', 64) }).Encode()); break;
            case "retirement-started": files.Publish(Path.Combine(directory, "Retired.bin"), (committed with { Phase = NativeEpochPhase.Retired }).Encode()); break;
            case "origin-differs":
                File.WriteAllBytes(Path.Combine(directory, "origin.bin"),
                    (NativeEpochRecord.Parse(provisional) with { Request = new string('9', 32) }).Encode());
                break;
            case "package-differs": Flip(Path.Combine(directory, "package.bin")); break;
            case "roles-differ": Flip(Path.Combine(directory, "roles.bin")); break;
            case "agent-differs": Flip(agent); break;
            case "agent-longer": File.AppendAllText(agent, "x"); break;
            case "agent-missing": File.Delete(agent); break;
            case "extra-file": File.WriteAllBytes(Path.Combine(app, "version.dll"), [1]); break;
            case "agent-writable-by-users": GrantUsersWrite(new FileInfo(agent)); break;
            case "current-writable-by-users": GrantUsersWrite(new FileInfo(current)); break;
            case "app-writable-by-users":
                var folder = new DirectoryInfo(app);
                var access = folder.GetAccessControl();
                access.AddAccessRule(new(new SecurityIdentifier(WellKnownSidType.BuiltinUsersSid, null), FileSystemRights.Write, AccessControlType.Allow));
                folder.SetAccessControl(access);
                break;
            case "app-junction": Directory.Move(app, outside); ManagedMailboxCorrectionTests.CreateJunction(app, outside); break;
            case "epoch-junction": Directory.Move(directory, outside); ManagedMailboxCorrectionTests.CreateJunction(directory, outside); break;
            case "agent-hard-link":
                Assert.True(CreateHardLinkW(outside, agent, 0));
                break;
        }
        try
        {
            var refusal = Record.Exception(() => Open(files, ServiceOf(directory))?.Dispose());
            Assert.True(refusal is IOException or InvalidDataException or UnauthorizedAccessException, refusal?.ToString() ?? "admitted");
            // The managed Agent does not start in its place either.
            Assert.NotNull(Record.Exception(() => Open(files, ManagedService)?.Dispose()));
        }
        finally
        {
            if (damage is "app-junction") { Directory.Delete(app); }
            if (damage is "epoch-junction") { Directory.Delete(directory); }
            if (Directory.Exists(outside)) { Directory.Delete(outside, recursive: true); }
            File.Delete(outside);
        }
    }

    // A standard user can create folders in ProgramData. Such a store is refused,
    // not taken as absent.
    [Fact]
    public async Task StoreOwnedByAStandardUserIsRefused()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        Commit(files, package);
        // The same complete store, opened in the product's trust mode.
        Assert.Throws<UnauthorizedAccessException>(() => WindowsNativeEpochFiles.OpenProtected(files.Root));
    }

    [Fact]
    public void ProductRootRequiresTheInstallersOwnerAndRecipe()
    {
        using var identity = WindowsIdentity.GetCurrent();
        var recipe = WindowsNativeEpochFiles.PublicRootSecurity();
        Assert.True(WindowsNativeEpochFiles.AcceptsPublicRoot(Descriptor(recipe)));
        recipe.SetOwner(identity.User!);
        Assert.False(WindowsNativeEpochFiles.AcceptsPublicRoot(Descriptor(recipe)));
        Assert.Throws<UnauthorizedAccessException>(() => WindowsNativeEpochFiles.RequireProtectedEntry(Descriptor(recipe)));
        static RawSecurityDescriptor Descriptor(DirectorySecurity security) => new(security.GetSecurityDescriptorBinaryForm(), 0);
    }

    private static WindowsNativeSelectedAgent? Open(WindowsNativeEpochFiles files, string? service) =>
        WindowsNativeSelectedAgent.Open(files.RetainView(), () => service);

    private static string Commit(WindowsNativeEpochFiles files, WindowsNativePackage package)
    {
        using var epoch = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
        epoch.CommitAfterBoundReadiness(new string('e', 64));
        return epoch.GenerationDirectory;
    }

    private static string ServiceOf(string directory) => $"\"{Path.Combine(directory, "app", "OpenBlade.Service.exe")}\"";

    private static void Flip(string path)
    {
        byte[] bytes = File.ReadAllBytes(path);
        bytes[^2] ^= 1;
        File.WriteAllBytes(path, bytes);
    }

    private static void GrantUsersWrite(FileInfo file)
    {
        var access = file.GetAccessControl();
        access.AddAccessRule(new(new SecurityIdentifier(WellKnownSidType.BuiltinUsersSid, null), FileSystemRights.Write, AccessControlType.Allow));
        file.SetAccessControl(access);
    }

    [System.Runtime.InteropServices.DllImport("kernel32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode, ExactSpelling = true)]
    [return: System.Runtime.InteropServices.MarshalAs(System.Runtime.InteropServices.UnmanagedType.Bool)]
    private static extern bool CreateHardLinkW(string link, string existing, nint attributes);
}
