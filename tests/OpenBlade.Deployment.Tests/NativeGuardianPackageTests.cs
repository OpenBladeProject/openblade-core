using System.Text.Json;
using System.Xml.Linq;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// A package that carries the Fan Stop guardian as a third role. Each test that
// reads one admits the guardian for itself: the readers and writers then take it
// like the other two images. ProductionRefuses... holds the closed constant.
// Private filesystem only, no image is started.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class NativeGuardianPackageTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    private const string GuardianFile = "OpenBlade.FanStop.Guardian.exe", GuardianEntry = @"app\" + GuardianFile;
    private const string Closed = "A native package with the Fan Stop guardian is not admitted.";
    private static readonly LocalDevNativePackageTrust Trust = LocalDevNativePackageTrust.Default;
    private static readonly string Ready = new('e', 64);
    private static readonly string[] Entries =
    [
        "app.reserved", "app", "verification.bin", "release.json", "release.sig", "package.bin", "roles.bin",
        @"app\OpenBlade.Service.exe", @"app\OpenBlade.SessionAgent.exe", GuardianEntry, "package.exe", "startup-owner.bin",
        "attempts.reserved", "attempts", @"attempts\custody.lock", "startup-policy.bin", "origin.bin", "Provisional.bin",
    ];

    private static byte[] Guardian(char nonce = 'b', byte marker = 3, string[]? imports = null) => WindowsNativeEpochTests.Image("guardian", nonce, marker, schema: 2,
        features: NativeArtifact.GuardianFeatures, capabilities: NativeArtifact.GuardianCapabilities, imports: imports);

    private static byte[] Inventory(byte[] service, byte[] agent, byte[]? guardian) => [.. WindowsNativeRoleInventory.CreateResource(
        new(new string('a', 40), Version.Parse("65535.1.2.3")),
        file => file == WindowsNativeRoleInventory.FileName(WindowsNativeRole.Service) ? [.. service]
            : file == WindowsNativeRoleInventory.FileName(WindowsNativeRole.SessionAgent) ? [.. agent] : [.. guardian!],
        guardian is null ? WindowsNativeInventoryVersion.ServiceAndAgent : WindowsNativeInventoryVersion.WithFanStopGuardian)];

    // The separate native folder with a guardian in it, when there is one.
    private static byte[] Bundle(byte[] service, byte[] agent, byte[]? guardian, byte[]? inventory = null, Action<XElement>? edit = null)
    {
        var managed = new Dictionary<string, byte[]> { ["OpenBlade.Service.dll"] = [5] };
        if (guardian is not null) { managed[@"native\openblade-fan-stop-guardian.exe"] = guardian; }
        return WindowsNativeInventoryBurnExtractorTests.SeparateBundle(inventory ?? Inventory(service, agent, guardian), service, agent, managed, edit);
    }

    internal static Task<WindowsNativePackage> Package(WindowsNativeEpochFiles files, char nonce = 'b', byte marker = 3, string[]? imports = null) => WindowsNativeEpochTests.Open(files,
        Bundle(WindowsNativeEpochTests.Image("service", nonce, schema: 2), WindowsNativeEpochTests.Image("agent", nonce, 2, schema: 2), Guardian(nonce, marker, imports)));

    private static NativeEpochRecord Current(WindowsNativeEpochFiles files) => NativeEpochRecord.Parse(files.ReadCurrent()!);

    private static WindowsNativeSelectedAgent? OpenAgent(WindowsNativeEpochFiles files, string directory) =>
        WindowsNativeSelectedAgent.Open(files.RetainView(), () => $"\"{Path.Combine(directory, "app", "OpenBlade.Service.exe")}\"");

    private static string Commit(WindowsNativeEpochFiles files, IAuthenticatedNativePackage package)
    {
        using var epoch = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
        epoch.CommitAfterBoundReadiness(Ready);
        return epoch.GenerationDirectory;
    }

    [Fact]
    public async Task ProductionRefusesEveryThreeRolePackageAndRecord()
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        // The bundle: its inventory has a version of its own, and without that the
        // guardian's name is an unexpected file in the native folder.
        Assert.Contains("size of the admitted version", (await Assert.ThrowsAsync<InvalidDataException>(() => Package(files))).Message, StringComparison.Ordinal);
        byte[] service = WindowsNativeEpochTests.Image("service", schema: 2), agent = WindowsNativeEpochTests.Image("agent", marker: 2, schema: 2);
        Assert.Contains("unexpected file", (await Assert.ThrowsAsync<InvalidDataException>(() => WindowsNativeEpochTests.Open(files,
            Bundle(service, agent, Guardian(), Inventory(service, agent, null))))).Message, StringComparison.Ordinal);

        NativePackageRecipe.AdmitGuardianForTest();
        using var package = await Package(files);
        byte[] record = package.Record;
        NativePackageRecipe.AdmitGuardianForTest(false);
        // The writer publishes nothing of a package that was opened before.
        Assert.Equal(Closed, Assert.Throws<InvalidDataException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid())).Message);
        Assert.Null(files.ReadCurrent());
        Assert.Equal(["owner"], Directory.EnumerateDirectories(files.Root).Select(Path.GetFileName));

        NativePackageRecipe.AdmitGuardianForTest();
        var request = Guid.NewGuid();
        var reservation = new NativeEpochReservation();
        string directory;
        byte[] selected;
        using (var epoch = WindowsNativeEpochTransaction.Begin(files, package, request, reservation: reservation))
        { directory = epoch.GenerationDirectory; epoch.CommitAfterBoundReadiness(Ready); selected = files.ReadCurrent()!; }
        OpenAgent(files, directory)!.Dispose();
        NativePackageRecipe.AdmitGuardianForTest(false);
        using var two = await WindowsNativeEpochTests.Package(files, nonce: 'c');
        Assert.Equal(Closed, Assert.Throws<InvalidDataException>(() => NativeEpochRecord.Parse(selected)).Message);
        Assert.Equal(Closed, Assert.Throws<InvalidDataException>(() => NativePackageRecipe.ReadPackageRecord(record)).Message);
        foreach (var refusal in new[]
        {
            Record.Exception(() => OpenAgent(files, directory)?.Dispose()),
            Record.Exception(() => WindowsNativeEpochTransaction.Begin(files, two, Guid.NewGuid()).Dispose()),
            await Record.ExceptionAsync(async () => (await WindowsNativeInstalledSelection.OpenForSetupAsync(Trust, files.RetainFixtureView(), default))?.Dispose()),
            await Record.ExceptionAsync(() => WindowsNativeUnstartedEpoch.RetireAsync(files, two, request, reservation, null, default)),
            Record.Exception(() => NativeCustodyAdmission.Admit(() => { var custody = ManagedMailboxNativeCustody.AcquireForTests(Trust, files.RetainFixtureView()); try { custody.RequireSafe(); return custody; } catch { custody.Dispose(); throw; } }, Trust).Dispose()),
        })
        { Assert.True(refusal is InvalidDataException or IOException or NativeCustodyFenceException or NativeRecoveryException, refusal?.ToString() ?? "admitted"); }
        Assert.Equal(selected, files.ReadCurrent());
    }

    [Fact]
    public async Task ThreeImagesAreWrittenCommittedReopenedAndRetired()
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await Package(files);
        var fields = NativeCanonical.ParseLines(package.Record, "OpenBlade.NativePackage.v3", 14);
        Assert.Equal("three-executables-static-crt-system-imports-v3", fields[10]);
        Assert.Equal(package.Guardian!.Encode(), Convert.FromBase64String(fields[12]));
        string directory;
        using (var epoch = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()))
        {
            directory = epoch.GenerationDirectory;
            Assert.Equal(package.Guardian.Id, epoch.Record.GuardianId);
            Assert.StartsWith("OpenBlade.NativeEpoch.v2\n", System.Text.Encoding.ASCII.GetString(files.ReadCurrent()!), StringComparison.Ordinal);
            string guardian = Path.Combine(directory, GuardianEntry);
            Assert.Equal(Guardian(), File.ReadAllBytes(guardian));
            Assert.Equal(["OpenBlade.FanStop.Guardian.exe", "OpenBlade.Service.exe", "OpenBlade.SessionAgent.exe"],
                Directory.EnumerateFileSystemEntries(Path.Combine(directory, "app")).Select(Path.GetFileName).Order(StringComparer.Ordinal));
            // Held like the other two for the whole transaction.
            foreach (string image in NativePackageRecipe.For(withGuardian: true).Images.Select(image => image.Entry))
            {
                Assert.Throws<IOException>(() => File.Delete(Path.Combine(directory, image)));
                Assert.Throws<IOException>(() => File.WriteAllBytes(Path.Combine(directory, image), [1]));
            }
            epoch.CommitAfterBoundReadiness(Ready);
        }
        using (var agent = OpenAgent(files, directory)!)
        {
            agent.RequireCurrent();
            Assert.Equal(new NativeVerifiedImage(GuardianFile, package.Guardian.Size, package.Guardian.Sha256), agent.VerifyImages()[2]);
            Assert.Equal(Path.Combine(directory, "app", "OpenBlade.SessionAgent.exe"), agent.AgentPath);
            Assert.EndsWith("+" + new string('a', 40), agent.Version, StringComparison.Ordinal);
        }
        using (var selection = await WindowsNativeInstalledSelection.OpenForSetupAsync(Trust, files.RetainFixtureView(), default))
        {
            Assert.Equal((NativeEpochPhase.Committed, package.Guardian.Id), (selection!.Record.Phase, selection.Record.GuardianId));
            Assert.Throws<IOException>(() => File.Delete(Path.Combine(directory, GuardianEntry)));
        }
        // Either version may follow the other in one store.
        using var two = await WindowsNativeEpochTests.Package(files, nonce: 'c');
        Commit(files, two);
        Assert.Equal((2, null), (Current(files).Ordinal, Current(files).GuardianId));
        using var three = await Package(files);
        Commit(files, three);
        Assert.Equal((3, package.Guardian.Id), (Current(files).Ordinal, Current(files).GuardianId));
        using (var next = WindowsNativeEpochTransaction.Begin(files, three, Guid.NewGuid()))
        { next.CommitAfterBoundReadiness(Ready); next.RetirePackageSelection(); }
        Assert.Equal((NativeEpochPhase.Retired, package.Guardian.Id), (Current(files).Phase, Current(files).GuardianId));
    }

    // The managed Service's own admission without a mailbox transfer.
    private static void Admit(WindowsNativeEpochFiles files) => NativeCustodyAdmission.Admit(() =>
    {
        var custody = ManagedMailboxNativeCustody.AcquireForTests(Trust, files.RetainFixtureView());
        try { custody.RequireSafe(); return custody; }
        catch { custody.Dispose(); throw; }
    }, Trust).Dispose();

    private static NativeEpochReservation Fail(WindowsNativeEpochFiles files, WindowsNativePackage package, Guid request, NativeEpochBoundary boundary)
    {
        var reservation = new NativeEpochReservation();
        // Only the injected stop counts: a publication that ran out of time on a
        // busy computer also throws an IOException, and leaves fewer files.
        Assert.Equal("prepare failed", Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(files, package, request, testCrashBoundary: reached =>
        { if (reached == boundary) { throw new IOException("prepare failed"); } }, reservation: reservation)).Message);
        return reservation;
    }

    [Fact]
    public async Task ANeverStartedEpochWithThreeImagesIsFinishedFromEveryPrefix()
    {
        NativePackageRecipe.AdmitGuardianForTest();
        for (int count = 0; count <= Entries.Length; count++)
        {
            using var files = ManagedMailboxCorrectionTests.Bootstrap();
            using var package = await Package(files);
            var request = Guid.NewGuid();
            var reservation = Fail(files, package, request, NativeEpochBoundary.PhaseWritten);
            string directory = Path.Combine(files.Root, reservation.Epoch!);
            var complete = Directory.EnumerateFiles(directory, "*", SearchOption.AllDirectories).ToDictionary(p => p, File.ReadAllBytes);
            Assert.Equal(Entries.Order(StringComparer.Ordinal), Directory.EnumerateFileSystemEntries(directory, "*", SearchOption.AllDirectories)
                .Select(path => Path.GetRelativePath(directory, path)).Order(StringComparer.Ordinal));
            foreach (string name in Entries.Skip(count).Reverse())
            {
                string path = Path.Combine(directory, name);
                if (Directory.Exists(path)) { Directory.Delete(path); } else { File.Delete(path); }
            }
            await WindowsNativeUnstartedEpoch.RetireAsync(files, package, request, reservation, null, default);
            Assert.Equal((reservation.Epoch, NativeEpochPhase.Retired, package.Guardian!.Id), (Current(files).Epoch, Current(files).Phase, Current(files).GuardianId));
            foreach (var (path, bytes) in complete) { Assert.Equal(bytes, File.ReadAllBytes(path)); }
            Admit(files);
        }
    }

    [Theory]
    [InlineData("torn")]
    [InlineData("empty")]
    [InlineData("other-guardian")]
    [InlineData("service")]
    public async Task ANeverStartedEpochWithAWrongThirdImageIsMovedAsideAndNotFinished(string held)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await Package(files);
        var request = Guid.NewGuid();
        var reservation = Fail(files, package, request, NativeEpochBoundary.OriginWritten);
        string path = Path.Combine(files.Root, reservation.Epoch!, GuardianEntry);
        byte[] wrong = held switch { "torn" => Guardian()[..^1], "empty" => [], "service" => package.ServiceImage.ToArray(), _ => Guardian(marker: 9) };
        File.WriteAllBytes(path, wrong);
        await WindowsNativeUnstartedEpoch.RetireAsync(files, package, request, reservation, null, default);
        Assert.False(reservation.ProvedNeverStarted);
        Assert.Equal(wrong, File.ReadAllBytes(Path.Combine(files.Abandoned, reservation.Epoch!, GuardianEntry)));
        Assert.Null(files.ReadCurrent());
        Assert.False(File.Exists(path));
        Admit(files);
    }

    // The package alone says how many images there are. A guardian's file beside
    // a two-role package is as foreign as any other, and nothing records it.
    [Fact]
    public async Task AGuardianFileMakesNoThreeRoleEpochOfATwoRolePackage()
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        var request = Guid.NewGuid();
        var reservation = Fail(files, package, request, NativeEpochBoundary.OriginWritten);
        File.WriteAllBytes(Path.Combine(files.Root, reservation.Epoch!, GuardianEntry), Guardian());
        await WindowsNativeUnstartedEpoch.RetireAsync(files, package, request, reservation, null, default);
        Assert.StartsWith("OpenBlade.NativeEpoch.v1\nRetired\n", System.Text.Encoding.ASCII.GetString(files.ReadCurrent()!), StringComparison.Ordinal);
        string directory = Commit(files, package);
        File.WriteAllBytes(Path.Combine(directory, GuardianEntry), Guardian());
        Assert.Throws<InvalidDataException>(() => OpenAgent(files, directory));
    }

    // Issue #1062's rule for an abandoned first install, with a third image.
    [Theory]
    [InlineData(null, true)]
    [InlineData("missing", true)]
    [InlineData("changed", false)]
    [InlineData("missing-below-later-entries", false)]
    [InlineData("extra", false)]
    [InlineData("origin", true)]
    [InlineData("two-role-origin", false)]
    public async Task AnAbandonedPreparationIsSupersededOnlyWithItsOwnThirdImage(string? change, bool superseded)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        Fail(files, package, Guid.NewGuid(), change is "missing-below-later-entries" or "origin" or "two-role-origin" ? NativeEpochBoundary.OriginWritten : NativeEpochBoundary.PackageWritten);
        string directory = Directory.EnumerateDirectories(files.Root).Single(path => Path.GetFileName(path) != "owner");
        string guardian = Path.Combine(directory, GuardianEntry);
        if (change is "missing") { File.Delete(guardian); File.Delete(Path.Combine(directory, "package.exe")); }
        if (change is "missing-below-later-entries") { File.Delete(guardian); }
        if (change is "changed") { File.WriteAllBytes(guardian, Guardian(marker: 9)); }
        if (change is "extra") { File.WriteAllBytes(Path.Combine(directory, "app", "extra.dll"), [1]); }
        if (change is "two-role-origin")
        {
            RewriteOrigin(directory, origin => origin with { GuardianId = null });
            // The policy names the origin it was written for, so only the guardian differs.
            const string header = "OpenBlade.NativeStartupPolicy.v1";
            string policy = Path.Combine(directory, "startup-policy.bin");
            string[] fields = NativeCanonical.ParseLines(File.ReadAllBytes(policy), header, 5);
            fields[1] = NativeCanonical.Digest(File.ReadAllBytes(Path.Combine(directory, "origin.bin")));
            File.WriteAllBytes(policy, NativeCanonical.Lines(header, fields));
        }
        if (superseded)
        {
            using var next = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
            Assert.Equal(1, next.Record.Ordinal);
        }
        else
        {
            Assert.Equal(NativeRecoveryReason.UnknownBootstrapHistory,
                Assert.Throws<NativeRecoveryException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid())).Reason);
        }
    }

    [Theory]
    [InlineData("guardian-missing")]
    [InlineData("guardian-renamed")]
    [InlineData("extra-file")]
    [InlineData("two-role-package")]
    [InlineData("two-role-epoch")]
    [InlineData("two-role-origin")]
    [InlineData("two-role-inventory")]
    public async Task ASelectionThatIsNotOneWholePackageVersionStartsNoAgent(string damage)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        using var two = await WindowsNativeEpochTests.Open(files, Bundle(package.ServiceImage.ToArray(), package.AgentImage.ToArray(), null));
        string directory = Commit(files, package);
        OpenAgent(files, directory)!.Dispose();
        string guardian = Path.Combine(directory, GuardianEntry);
        // Every record that commits to the changed one is written again, so only the version differs.
        void Rewrite(Func<NativeEpochRecord, NativeEpochRecord> change, byte[]? packageRecord = null)
        {
            if (packageRecord is not null) { File.WriteAllBytes(Path.Combine(directory, "package.bin"), packageRecord); }
            var record = change(Current(files));
            File.WriteAllBytes(Path.Combine(directory, "origin.bin"), (record with { Phase = NativeEpochPhase.Provisional, Readiness = new string('0', 64) }).Encode());
            File.WriteAllBytes(Path.Combine(directory, "Committed.bin"), record.Encode());
            File.WriteAllBytes(Path.Combine(files.Root, WindowsNativeEpochTransaction.FrontierName(record)), record.Encode());
            files.PublishCurrent(record.Encode());
        }
        switch (damage)
        {
            case "guardian-missing": File.Delete(guardian); break;
            case "guardian-renamed": File.Move(guardian, Path.Combine(directory, "app", "guardian.exe")); break;
            case "extra-file": File.WriteAllBytes(Path.Combine(directory, "app", "version.dll"), [1]); break;
            case "two-role-package":
                // The epoch still names a guardian; the package and its files do not.
                File.WriteAllBytes(Path.Combine(directory, "roles.bin"), two.Inventory);
                File.Delete(guardian);
                Rewrite(record => record with { Package = NativeCanonical.Digest(two.Record) }, two.Record);
                break;
            case "two-role-epoch": Rewrite(record => record with { GuardianId = null }); break;
            case "two-role-origin": RewriteOrigin(directory, origin => origin with { GuardianId = null }); break;
            case "two-role-inventory":
                File.WriteAllBytes(Path.Combine(directory, "roles.bin"), two.Inventory);
                byte[] swapped = Encode(package.Record, fields => fields[7] = NativeCanonical.Digest(two.Inventory));
                Rewrite(record => record with { Package = NativeCanonical.Digest(swapped) }, swapped);
                break;
        }
        var refusal = Record.Exception(() => OpenAgent(files, directory)?.Dispose());
        Assert.True(refusal is IOException or InvalidDataException, refusal?.ToString() ?? "admitted");
        // Setup's own reader refuses it as well, except for an unknown file, which it never lists.
        if (damage != "extra-file")
        {
            var setup = await Record.ExceptionAsync(async () => (await WindowsNativeInstalledSelection.OpenForSetupAsync(Trust, files.RetainFixtureView(), default))?.Dispose());
            Assert.True(setup is IOException or InvalidDataException or NativeRecoveryException, setup?.ToString() ?? "admitted");
        }
    }

    private static void RewriteOrigin(string directory, Func<NativeEpochRecord, NativeEpochRecord> change)
    {
        string path = Path.Combine(directory, "origin.bin");
        File.WriteAllBytes(path, change(NativeEpochRecord.Parse(File.ReadAllBytes(path))).Encode());
    }

    private static byte[] Encode(byte[] packageRecord, Action<string[]> change)
    {
        string[] fields = NativeCanonical.ParseLines(packageRecord, "OpenBlade.NativePackage.v3", 14);
        change(fields);
        return NativeCanonical.Lines("OpenBlade.NativePackage.v3", fields);
    }

    // An artifact id names one image for good, also when only the guardian repeats it.
    [Fact]
    public async Task TheGuardiansIdNamesOneImageInAStore()
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var first = await Package(files);
        using var changed = await Package(files, marker: 9);
        Commit(files, first);
        byte[] selected = files.ReadCurrent()!;
        var refusal = Record.Exception(() => WindowsNativeEpochTransaction.Begin(files, changed, Guid.NewGuid()).Dispose());
        Assert.True(refusal is IOException or InvalidDataException, refusal?.ToString() ?? "admitted");
        Assert.Equal(selected, files.ReadCurrent());
        Commit(files, first);
    }

    public static TheoryData<string> WrongPackages() => ["guardian-of-another-build", "guardian-in-the-service-slot", "guardian-in-the-agent-slot", "guardian-also-in-the-service-slot",
        "agent-as-guardian", "service-as-guardian", "guardian-not-listed", "guardian-listed-but-absent", "guardian-in-a-two-role-inventory",
        "client-in-the-service", "guardian-outside-setup", "unknown-native-file", "guardian-twice"];

    [Theory]
    [MemberData(nameof(WrongPackages))]
    public async Task APackageWhoseThreeImagesAreNotExactIsRefused(string change)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        byte[] service = WindowsNativeEpochTests.Image("service", schema: 2), agent = WindowsNativeEpochTests.Image("agent", marker: 2, schema: 2), guardian = Guardian();
        const string client = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-fan-stop-guardian-client-v1,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        XNamespace burn = "http://wixtoolset.org/schemas/v4/2008/Burn";
        byte[] bundle = change switch
        {
            "guardian-of-another-build" => Bundle(service, agent, Guardian('c')),
            "guardian-in-the-service-slot" => Bundle(guardian, agent, service),
            "guardian-in-the-agent-slot" => Bundle(service, guardian, agent),
            "guardian-also-in-the-service-slot" => Bundle(Guardian(marker: 4), agent, guardian),
            "agent-as-guardian" => Bundle(service, agent, WindowsNativeEpochTests.Image("agent", marker: 9, schema: 2)),
            "service-as-guardian" => Bundle(service, agent, WindowsNativeEpochTests.Image("service", marker: 9, schema: 2)),
            "guardian-not-listed" => Bundle(service, agent, guardian, Inventory(service, agent, Guardian(marker: 9))),
            "guardian-listed-but-absent" => Bundle(service, agent, null, Inventory(service, agent, guardian)),
            "guardian-in-a-two-role-inventory" => Bundle(service, agent, guardian, Inventory(service, agent, null)),
            "client-in-the-service" => Bundle(WindowsNativeEpochTests.Image("service", schema: 2, temporary: true, features: client), agent, guardian),
            "guardian-outside-setup" => Bundle(service, agent, guardian, edit: root => root.Descendants(burn + "PayloadRef")
                .Where(e => (string?)e.Attribute("Id") == Id(root)).ToList().ForEach(e =>
                { e.Remove(); root.Descendants(burn + "ExePackage").First().Add(e); })),
            "unknown-native-file" => Bundle(service, agent, guardian, edit: root => root.Descendants(burn + "Payload")
                .Single(e => (string?)e.Attribute("FilePath") == @"payload\OpenBlade.Service.dll").SetAttributeValue("FilePath", @"payload\native\version.dll")),
            "guardian-twice" => Bundle(service, agent, guardian, edit: root => root.Descendants(burn + "Payload")
                .Single(e => (string?)e.Attribute("FilePath") == @"payload\OpenBlade.Service.dll").SetAttributeValue("FilePath", @"payload\native\copy\openblade-fan-stop-guardian.exe")),
            _ => throw new ArgumentOutOfRangeException(nameof(change)),
        };
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        await Assert.ThrowsAsync<InvalidDataException>(async () => (await WindowsNativeEpochTests.Open(files, bundle)).Dispose());
        // The same bundle without the change opens.
        using var package = await WindowsNativeEpochTests.Open(files, Bundle(service, agent, guardian));
        Assert.NotNull(package.Guardian);

        string? Id(XElement root) => (string?)root.Descendants(burn + "Payload").Single(e => (string?)e.Attribute("FilePath") == @"payload\native\openblade-fan-stop-guardian.exe").Attribute("Id");
    }

    // The images are not read when the inventory's size already tells they are the wrong set.
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void TheInventorySizeDecidesWhetherTheGuardianIsThere(bool listed)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        byte[] service = WindowsNativeEpochTests.Image("service", schema: 2), agent = WindowsNativeEpochTests.Image("agent", marker: 2, schema: 2), guardian = Guardian();
        var error = Assert.Throws<InvalidDataException>(() => Extract(Bundle(service, agent, listed ? null : guardian, Inventory(service, agent, listed ? guardian : null))));
        Assert.StartsWith("The native role images are not the ones the inventory lists.", error.Message, StringComparison.Ordinal);
    }

    private static WindowsNativeInventoryBurnExtractor.RoleExtraction Extract(byte[] bundle)
    {
        using var stream = new MemoryStream(bundle);
        return WindowsNativeInventoryBurnExtractor.ExtractRoles(stream, WindowsNativeBurnProfile.AuthoredOpenBlade, "65535.1.2.3", default);
    }

    // The managed product installs its own guardian, under the name the native one gets in an epoch.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void TheManagedGuardianIsNeverARole(bool admitted)
    {
        NativePackageRecipe.AdmitGuardianForTest(admitted);
        byte[] service = WindowsNativeEpochTests.Image("service", schema: 2), agent = WindowsNativeEpochTests.Image("agent", marker: 2, schema: 2);
        foreach (string file in (string[])[GuardianFile, "openblade-fan-stop-guardian.exe"])
        {
            var managed = new Dictionary<string, byte[]> { [file] = [9], ["OpenBlade.Service.dll"] = [5] };
            Assert.Null(Extract(WindowsNativeInventoryBurnExtractorTests.SharedBundle(WindowsNativeInventoryBurnExtractorTests.Resource(), managed)).Guardian);
        }
        Assert.Null(Extract(WindowsNativeInventoryBurnExtractorTests.SeparateBundle(Inventory(service, agent, null), service, agent,
            new Dictionary<string, byte[]> { [GuardianFile] = [9], ["OpenBlade.Service.dll"] = [5] })).Guardian);
    }

    [Theory]
    [InlineData("openblade-fan-stop-guardian.exe", true)]
    [InlineData("FixtureBA2.exe", false)]
    public void ABootstrapperFileMayNotCarryTheGuardiansName(string name, bool refused)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        byte[] bundle = Bundle(WindowsNativeEpochTests.Image("service", schema: 2), WindowsNativeEpochTests.Image("agent", marker: 2, schema: 2), Guardian(),
            edit: root => root.Descendants().Single(e => (string?)e.Attribute("Id") == "UX1").SetAttributeValue("FilePath", name));
        if (refused) { Assert.StartsWith("The Burn UX payload mapping", Assert.Throws<InvalidDataException>(() => Extract(bundle)).Message, StringComparison.Ordinal); }
        else { Assert.NotNull(Extract(bundle).Guardian); }
    }

    // The import table of a release guardian image, read without executing it.
    // native_package/guardian_role_tests.rs pins the same set for the Rust inspector.
    private static readonly string[] RealGuardianImports = ["advapi32.dll", "api-ms-win-core-synch-l1-2-0.dll", "bcryptprimitives.dll", "cfgmgr32.dll", "combase.dll",
        "crypt32.dll", "dxgi.dll", "gdi32.dll", "hid.dll", "kernel32.dll", "ntdll.dll", "ole32.dll", "pdh.dll", "setupapi.dll", "shell32.dll", "user32.dll", "wintrust.dll"];

    // Its GPU sampler imports two DLLs that nobody has reviewed for a package yet.
    [Fact]
    public async Task TheRealGuardianIsRefusedUntilItsImportsAreReviewed()
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string[] reviewed = [.. RealGuardianImports.Except(["dxgi.dll", "pdh.dll"])];
        using (var package = await Package(files, imports: reviewed)) { Assert.Equal(string.Join(',', reviewed), package.Guardian!.Imports); }
        foreach (string[] imports in (string[][])[RealGuardianImports, [.. reviewed, "dxgi.dll"], [.. reviewed, "pdh.dll"]])
        {
            Assert.Equal("Unreviewed external import contract.",
                (await Assert.ThrowsAsync<InvalidDataException>(async () => (await Package(files, imports: imports)).Dispose())).Message);
        }
    }

    [Fact]
    public async Task AThreeRolePackageFitsAtTheIdentityBound()
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var bound = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "native-identity-bound-v1.json")));
        byte[] Role(string name) => WindowsNativeEpochTests.Base64(bound.RootElement.GetProperty("cases").EnumerateArray().Single(c => c.GetProperty("name").GetString() == name), "image");
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Open(files, Bundle(Role("service-at-bound"), Role("agent-at-bound"), Guardian('c')));
        Assert.InRange(package.Record.Length, 12_000, 16384);
        var (recipe, fields) = NativePackageRecipe.ReadPackageRecord(package.Record);
        Assert.Equal([package.Service.Encode(), package.Agent.Encode(), package.Guardian!.Encode()],
            recipe.Images.Select(image => Convert.FromBase64String(fields[image.RecordField])));
    }

    // tools/openblade-windows-host native_package/guardian_role_tests.rs generates
    // the data from the Rust table and records.
    [Fact]
    public async Task BothLanguagesStateOneTableAndTheSameRecords()
    {
        await Task.CompletedTask;
        NativePackageRecipe.AdmitGuardianForTest();
        using var data = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "native-package-v3.json")));
        var root = data.RootElement;
        byte[] Bytes(string name) => WindowsNativeEpochTests.Base64(root, name);
        Assert.Equal(2, root.GetProperty("recipes").GetArrayLength());
        foreach (var (expected, recipe) in root.GetProperty("recipes").EnumerateArray().Zip([NativePackageRecipe.For(false), NativePackageRecipe.For(true)]))
        {
            Assert.Equal(expected.GetProperty("name").GetString(), recipe.Name);
            Assert.Equal(expected.GetProperty("packageHeader").GetString(), recipe.PackageHeader);
            Assert.Equal(expected.GetProperty("packageFields").GetInt32() + 1, recipe.PackageLines);
            Assert.Equal(expected.GetProperty("epochHeader").GetString(), recipe.EpochHeader);
            Assert.Equal(expected.GetProperty("epochFields").GetInt32() + 1, recipe.EpochLines);
            Assert.Equal(WindowsNativeEpochTests.Base64(expected, "inventoryHeader"), recipe.InventoryHeader.ToArray());
            Assert.Equal(expected.GetProperty("images").EnumerateArray().Select(image => new NativePackageImage(image.GetProperty("file").GetString()!,
                image.GetProperty("role").GetString()!, image.GetProperty("recordField").GetInt32())), recipe.Images);
        }
        Assert.Equal((root.GetProperty("guardianFeatures").GetString(), root.GetProperty("guardianCapabilities").GetString()),
            (NativeArtifact.GuardianFeatures, NativeArtifact.GuardianCapabilities));

        byte[][] images = [.. root.GetProperty("roles").EnumerateArray().Select(role => WindowsNativeEpochTests.Base64(role, "image"))];
        string[] ids = [.. root.GetProperty("roles").EnumerateArray().Zip(images).Select(role =>
        {
            var artifact = NativeArtifact.Inspect([.. role.Second], role.First.GetProperty("role").GetString()!, new string('a', 40));
            Assert.Equal(WindowsNativeEpochTests.Base64(role.First, "record"), artifact.Encode());
            return artifact.Id;
        })];
        var (three, fields) = NativePackageRecipe.ReadPackageRecord(Bytes("package"));
        Assert.True(three.HasGuardian);
        Assert.Equal(Bytes("package"), NativeCanonical.Lines(three.PackageHeader, fields));
        Assert.Equal(Bytes("inventory"), Inventory(root.GetProperty("inventory"), images));
        Assert.Equal(fields[7], NativeCanonical.Digest(Bytes("inventory")));
        var epoch = NativeEpochRecord.Parse(Bytes("epoch"));
        Assert.Equal(Bytes("epoch"), epoch.Encode());
        Assert.Equal((ids[0], ids[1], ids[2], NativeCanonical.Digest(Bytes("package"))), (epoch.ServiceId, epoch.AgentId, epoch.GuardianId, epoch.Package));
        foreach (var refused in root.GetProperty("refusedEpochs").EnumerateArray())
        { Assert.Throws<InvalidDataException>(() => NativeEpochRecord.Parse(WindowsNativeEpochTests.Base64(refused, "record"))); }
        foreach (var refused in root.GetProperty("refusedPackages").EnumerateArray())
        { Assert.Throws<InvalidDataException>(() => NativePackageRecipe.ReadPackageRecord(WindowsNativeEpochTests.Base64(refused, "record"))); }

        // The build is read from the resource, so only its layout and digests are compared.
        static byte[] Inventory(JsonElement resource, byte[][] images)
        {
            byte[] bytes = resource.GetBytesFromBase64();
            int build = NativePackageRecipe.For(true).InventoryHeader.Length;
            int Word(int index) => System.Buffers.Binary.BinaryPrimitives.ReadUInt16LittleEndian(bytes.AsSpan(build + 20 + 2 * index));
            var identity = new WindowsNativeBuildIdentity(Convert.ToHexStringLower(bytes.AsSpan(build, 20)), new(Word(0), Word(1), Word(2), Word(3)));
            int next = 0;
            return [.. WindowsNativeRoleInventory.CreateResource(identity, _ => [.. images[next++]], WindowsNativeInventoryVersion.WithFanStopGuardian)];
        }
    }
}
