using System.ComponentModel;
using System.Diagnostics;
using Microsoft.Extensions.Logging.Abstractions;
using OpenBlade.Deployment;
using OpenBlade.DeploymentBroker;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.DeploymentBroker.Tests;

// The broker's health probe, payload check and startup check over a selected
// native epoch. Every store and payload is a private fixture: no installed
// service, store or Program Files entry is read, and no image starts.
public sealed class NativeSelectionTests : IDisposable
{
    private const string TargetVersion = CommittedNativeStore.LocalDevVersion;
    private static readonly string TargetRevision = CommittedNativeStore.Revision;
    private const string ManagedService = "OpenBlade.Service.exe";
    private readonly string root = Path.Combine(
        Path.GetTempPath(), "OpenBlade.DeploymentBroker.Tests", Guid.NewGuid().ToString("N"));
    private readonly CommittedNativeStore store = new();

    private string InstallDirectory => Path.Combine(root, "OpenBlade");

    [Fact]
    public async Task Probe_AcceptsTheServiceOfTheVerifiedSelection()
    {
        store.Commit();

        Assert.Equal(BrokerServiceObservation.Healthy, await ObserveAsync(Evidence(store.ServiceCommand)));
    }

    [Theory]
    [InlineData("not-running")]
    [InlineData("shared-process")]
    [InlineData("demand-start")]
    [InlineData("wrong-account")]
    [InlineData("missing-directory")]
    [InlineData("missing-executable")]
    [InlineData("directory-reparse")]
    public async Task Probe_KeepsTheManagedServicePolicyForANativeService(string mutation)
    {
        store.Commit();
        BrokerServiceConfigurationEvidence evidence = Evidence(store.ServiceCommand);
        evidence = mutation switch
        {
            "not-running" => evidence with { IsRunning = false },
            "shared-process" => evidence with { ServiceType = 0x20 },
            "demand-start" => evidence with { StartType = 3 },
            "wrong-account" => evidence with { StartName = @"NT AUTHORITY\LocalService" },
            "missing-directory" => evidence with { InstallDirectoryExists = false },
            "missing-executable" => evidence with { ExecutableExists = false },
            "directory-reparse" => evidence with { InstallDirectoryIsReparsePoint = true },
            _ => throw new InvalidOperationException("Unknown service mutation."),
        };

        Assert.Equal(BrokerServiceObservation.Indeterminate, await ObserveAsync(evidence));
    }

    [Theory]
    [InlineData("managed-path")]
    [InlineData("other-epoch")]
    [InlineData("outside-store")]
    [InlineData("agent-image")]
    [InlineData("unquoted")]
    [InlineData("arguments")]
    public async Task Probe_RefusesEveryOtherServicePathWhileAnEpochIsSelected(string path)
    {
        store.Commit();
        string other = store.ServiceCommand;
        store.Commit();
        string command = path switch
        {
            "managed-path" => $"\"{WindowsBrokerServiceHealthProbe.ExpectedExecutablePath}\"",
            "other-epoch" => other,
            "outside-store" => $"\"{Path.Combine(root, "app", ManagedService)}\"",
            "agent-image" => $"\"{store.AgentPath}\"",
            "unquoted" => store.ServicePath,
            "arguments" => store.ServiceCommand + " --service",
            _ => throw new InvalidOperationException("Unknown service path."),
        };

        Assert.Equal(BrokerServiceObservation.Indeterminate, await ObserveAsync(Evidence(command)));
    }

    [Theory]
    [InlineData("service-changed")]
    [InlineData("service-missing")]
    [InlineData("agent-changed")]
    [InlineData("extra-image")]
    [InlineData("package-changed")]
    public async Task Probe_RefusesAnEpochThatDiffersFromItsPackage(string damage)
    {
        store.Commit();
        Damage(damage);

        Assert.Equal(BrokerServiceObservation.Indeterminate, await ObserveAsync(Evidence(store.ServiceCommand)));
    }

    // Neither backend is healthy while Setup is between two of them.
    [Theory]
    [InlineData("next-started")]
    [InlineData("next-selected")]
    [InlineData("retirement-started")]
    [InlineData("retired")]
    [InlineData("unresolved")]
    public async Task Probe_RefusesAHalfFinishedSwitch(string stage)
    {
        store.Commit();
        Interrupt(stage);

        Assert.Equal(BrokerServiceObservation.Indeterminate, await ObserveAsync(Evidence(store.ServiceCommand)));
        if (stage is not ("retired" or "unresolved"))
        {
            Assert.Equal(BrokerServiceObservation.Indeterminate, await ObserveAsync(Evidence(ManagedCommand)));
        }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task Probe_RefusesASelectionThatChangesDuringTheCheck(bool committed)
    {
        store.Commit();
        BrokerServiceConfigurationEvidence evidence = Evidence(store.ServiceCommand);
        int reads = 0;
        WindowsBrokerServiceHealthProbe probe = new(
            () =>
            {
                if (++reads == 2)
                {
                    if (committed) { store.Commit(); } else { store.BeginNext(selected: false); }
                }

                return evidence;
            },
            store.Open);

        Assert.Equal(BrokerServiceObservation.Indeterminate, await probe.ObserveAsync(CancellationToken.None));
        Assert.Equal(2, reads);
    }

    [Theory]
    [InlineData("stopped")]
    [InlineData("restarted")]
    [InlineData("reconfigured")]
    [InlineData("removed")]
    public async Task Probe_RefusesAServiceThatChangesDuringTheCheck(string change)
    {
        store.Commit();
        BrokerServiceConfigurationEvidence first = Evidence(store.ServiceCommand);
        BrokerServiceConfigurationEvidence second = change switch
        {
            "stopped" => first with { IsRunning = false },
            "restarted" => first with { ProcessId = first.ProcessId + 4 },
            "reconfigured" => first with { BinaryPath = ManagedCommand },
            "removed" => first with { Exists = false },
            _ => throw new InvalidOperationException("Unknown service change."),
        };
        Queue<BrokerServiceConfigurationEvidence> reads = new([first, second]);
        WindowsBrokerServiceHealthProbe probe = new(reads.Dequeue, store.Open);

        Assert.Equal(BrokerServiceObservation.Indeterminate, await probe.ObserveAsync(CancellationToken.None));
    }

    // Without a selected epoch the managed policy decides alone, from one read
    // of the service, also after a return to the managed backend.
    [Theory]
    [InlineData(null)]
    [InlineData("retired")]
    [InlineData("unresolved")]
    public async Task Probe_LeavesTheManagedServiceUnchanged(string? ended)
    {
        if (ended is not null)
        {
            store.Commit();
            Interrupt(ended);
        }

        int reads = 0;
        WindowsBrokerServiceHealthProbe Probe(BrokerServiceConfigurationEvidence evidence) =>
            new(() => { reads++; return evidence; }, store.Open);

        Assert.Equal(BrokerServiceObservation.Healthy,
            await Probe(Evidence(ManagedCommand)).ObserveAsync(CancellationToken.None));
        Assert.Equal(1, reads);
        Assert.Equal(BrokerServiceObservation.Indeterminate,
            await Probe(Evidence(ManagedCommand) with { ExecutableExists = false }).ObserveAsync(CancellationToken.None));
        Assert.Equal(BrokerServiceObservation.Indeterminate,
            await Probe(Evidence($"\"{Path.Combine(root, ManagedService)}\"")).ObserveAsync(CancellationToken.None));
        Assert.Equal(BrokerServiceObservation.Absent,
            await Probe(Evidence(ManagedCommand) with { Exists = false }).ObserveAsync(CancellationToken.None));
    }

    [Fact]
    public async Task Payload_IncludesTheNativeImagesAndKeepsTheManagedHash()
    {
        InstallManagedPayload();
        BrokerInstalledState managed = await ReadAsync(() => null);
        Assert.Equal(ExpectedManagedHash(), managed.PayloadSha256);

        store.Commit();
        BrokerInstalledState native = await ReadAsync(store.Open);
        Assert.Equal(TargetVersion, native.Version);
        Assert.Equal(managed.ProductVersion, native.ProductVersion);
        Assert.NotEqual(managed.PayloadSha256, native.PayloadSha256);

        // The same package in another epoch is the same payload.
        store.Commit();
        Assert.Equal(native, await ReadAsync(store.Open));

        // The managed backend after a return is the managed payload again.
        store.Select(NativeEpochPhase.Retired);
        Assert.Equal(managed, await ReadAsync(() => store.Open(() => ManagedCommand)));
    }

    [Theory]
    [InlineData("service-changed")]
    [InlineData("service-missing")]
    [InlineData("agent-changed")]
    [InlineData("extra-image")]
    [InlineData("package-changed")]
    [InlineData("next-started")]
    [InlineData("next-selected")]
    [InlineData("retirement-started")]
    [InlineData("retired")]
    public async Task Payload_IsUnavailableForAnUnverifiedSelection(string damage)
    {
        InstallManagedPayload();
        store.Commit();
        BrokerInstalledState before = await ReadAsync(store.Open);
        if (damage is "next-started" or "next-selected" or "retirement-started" or "retired")
        {
            Interrupt(damage);
        }
        else
        {
            Damage(damage);
        }

        Exception refusal = await Assert.ThrowsAnyAsync<Exception>(() => ReadAsync(store.Open));
        Assert.True(refusal is IOException or InvalidDataException, refusal.ToString());
        BrokerPostInstallVerification verification = await VerifyAsync(before, store.Open);
        Assert.False(verification.ExactTargetInstalled);
        Assert.False(verification.ExactPreviousStateRestored);
    }

    [Theory]
    [InlineData("65535.1.2.1", null)]
    [InlineData(TargetVersion, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")]
    public async Task Payload_RefusesANativeBuildBesideAnotherManagedBuild(string version, string? revision)
    {
        InstallManagedPayload();
        store.Commit(version, revision);

        await Assert.ThrowsAsync<InvalidDataException>(() => ReadAsync(store.Open));
    }

    // Publish.ps1 sets no version for a Stable release, so its managed files
    // state what this build gives the broker's own assembly.
    [Fact]
    public async Task Payload_AcceptsTheNativeImagesOfItsStableBuild()
    {
        string stable = typeof(WindowsBrokerInstalledStateVerifier).Assembly.Location;
        InstallManagedPayload(stable);
        string stated = FileVersionInfo.GetVersionInfo(stable).ProductVersion!;
        Assert.Matches(@"^[0-9]+\.[0-9]+\.[0-9]+\+[0-9a-f]{40}$", stated);
        string[] parts = stated.Split('+');
        store.Commit(parts[0] + ".0", parts[1]);

        Assert.Equal(stated, (await ReadAsync(store.Open)).ProductVersion);

        store.Commit(parts[0] + ".1", parts[1]);
        await Assert.ThrowsAsync<InvalidDataException>(() => ReadAsync(store.Open));
    }

    // The managed bytes as before, then the package record and each native image.
    // Another package of the same build is another payload.
    [Fact]
    public async Task Payload_HashCoversThePackageAndEachNativeImage()
    {
        InstallManagedPayload();
        store.Commit();
        BrokerInstalledState first = await ReadAsync(store.Open);
        Assert.Equal(ExpectedNativeHash(), first.PayloadSha256);

        store.Commit(serviceImage: "another native service image");
        BrokerInstalledState second = await ReadAsync(store.Open);
        Assert.Equal(ExpectedNativeHash(), second.PayloadSha256);
        Assert.Equal(first.ProductVersion, second.ProductVersion);
        Assert.NotEqual(first.PayloadSha256, second.PayloadSha256);
    }

    [Fact]
    public async Task Payload_RefusesASelectionThatChangesWhileItIsRead()
    {
        InstallManagedPayload();
        store.Commit();

        await Assert.ThrowsAsync<IOException>(() => ReadAsync(() =>
        {
            WindowsNativeSelectedAgent? opened = store.Open();
            store.Commit();
            return opened;
        }));
    }

    [Fact]
    public async Task Payload_NeverReportsASelectedNativeInstallationAsNotInstalled()
    {
        store.Commit();

        await Assert.ThrowsAsync<InvalidDataException>(() => ReadAsync(store.Open));
    }

    [Fact]
    public async Task Verification_AcceptsTheExactNativeTarget()
    {
        InstallManagedPayload();
        BrokerInstalledState before = await ReadAsync(() => null);
        store.Commit();

        BrokerPostInstallVerification verification = await VerifyAsync(before, store.Open);

        Assert.True(verification.ExactTargetInstalled);
        Assert.True(verification.ServiceHealthy);
        Assert.True(verification.NativeSelected);
        // The managed payload alone is not the state before a native install.
        Assert.False(verification.ExactPreviousStateRestored);
    }

    [Theory]
    [InlineData("other-epoch")]
    [InlineData("back-to-managed")]
    [InlineData("started")]
    public async Task Verification_RequiresOneSelectionForPayloadAndService(string change)
    {
        InstallManagedPayload();
        store.Commit();
        BrokerInstalledState before = await ReadAsync(store.Open);
        Func<string?> command = () => store.ServiceCommand;
        WindowsBrokerInstalledStateVerifier verifier = Verifier(() => store.Open(() => command()), () =>
        {
            switch (change)
            {
                case "other-epoch": store.Commit(); break;
                case "back-to-managed": store.Select(NativeEpochPhase.Retired); command = () => ManagedCommand; break;
                case "started": store.BeginNext(selected: false); break;
            }
        });

        BrokerPostInstallVerification verification = await verifier.VerifyCurrentStateAsync(
            before, TargetVersion, TargetRevision, CancellationToken.None);

        Assert.False(verification.ServiceHealthy);
        Assert.False(verification.ExactPreviousStateRestored);
    }

    [Fact]
    public async Task Verification_RefusesANativeSelectionThatAppearsAfterAManagedPayload()
    {
        InstallManagedPayload();
        bool native = false;
        WindowsBrokerInstalledStateVerifier verifier = Verifier(
            () => native ? store.Open() : null,
            () => { store.Commit(); native = true; });

        BrokerPostInstallVerification verification = await verifier.VerifyCurrentStateAsync(
            await ReadAsync(() => null), TargetVersion, TargetRevision, CancellationToken.None);

        Assert.False(verification.ServiceHealthy);
        Assert.False(verification.NativeSelected);
    }

    // CPU voltage validation starts a host bound to the managed Service. A
    // native selection must not become a way to reach that launch.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task CpuVoltageTargetIsNeverANativeSelection(bool native)
    {
        InstallManagedPayload();
        store.Commit();
        Func<WindowsNativeSelectedAgent?> open = native ? store.Open : () => null;

        BrokerPostInstallVerification verification = await Verifier(open).VerifyAfterInstallAsync(
            BrokerInstalledState.NotInstalled, CpuVoltageRelease(), CancellationToken.None);

        Assert.True(verification.ServiceHealthy);
        Assert.Equal(!native, verification.ExactTargetInstalled);
    }

    [Fact]
    public async Task CpuVoltageTargetIsNotHealthyWhenASelectionAppearsDuringTheCheck()
    {
        InstallManagedPayload();
        BrokerInstalledState before = await ReadAsync(() => null);
        bool native = false;

        BrokerPostInstallVerification verification = await Verifier(
            () => native ? store.Open() : null,
            () => { store.Commit(); native = true; }).VerifyAfterInstallAsync(before, CpuVoltageRelease(), CancellationToken.None);

        Assert.False(verification.ServiceHealthy);
        Assert.False(verification.ExactPreviousStateRestored);
    }

    // The two product constructors read the installed selection and service.
    [Fact]
    public void ProductChecksReadTheInstalledSelection()
    {
        WindowsBrokerServiceHealthProbe probe = new();
        Assert.Equal(nameof(WindowsBrokerServiceConfigurationReader.Read), Reader(probe, "readService").Name);
        Assert.Equal(typeof(WindowsBrokerServiceConfigurationReader), Reader(probe, "readService").DeclaringType);
        Assert.Equal(nameof(WindowsNativeSelectedAgent.OpenProduct), Reader(probe, "openNative").Name);
        Assert.Equal(typeof(WindowsBrokerNativeSelection),
            Reader(new WindowsBrokerInstalledStateVerifier(probe), "openNative").DeclaringType);

        static System.Reflection.MethodInfo Reader(object check, string field) => ((Delegate)check.GetType()
            .GetField(field, System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance)!
            .GetValue(check)!).Method;
    }

    // What the installed-selection reader learns from the service configuration.
    [Fact]
    public void InstalledSelectionReadsTheCommandOfAnExistingService()
    {
        BrokerServiceConfigurationEvidence evidence = Evidence(ManagedCommand);
        Assert.Equal(ManagedCommand, WindowsBrokerNativeSelection.ReadServiceCommand(() => evidence));
        Assert.Null(WindowsBrokerNativeSelection.ReadServiceCommand(() => evidence with { Exists = false }));
        // Unreadable is not absent.
        Win32Exception denied = new(5);
        Assert.Same(denied, Assert.Throws<IOException>(() =>
            WindowsBrokerNativeSelection.ReadServiceCommand(() => throw denied)).InnerException);
    }

    private static OpenBladeVerifiedRelease CpuVoltageRelease()
    {
        OpenBladeReleaseManifest manifest = new()
        {
            SchemaVersion = 2,
            SignatureAlgorithm = "",
            SigningKeyCurve = "",
            SigningKeyId = "",
            Channel = "",
            Product = "",
            Version = TargetVersion,
            SourceRevision = TargetRevision,
            Architecture = "",
            InstallerFileName = "",
            BundleId = "",
            ProviderKey = "",
            UpgradeCode = "",
            InstallerSha256 = "",
            CpuVoltageServiceVersion = $"{TargetVersion}+{TargetRevision}",
        };
        return new(manifest, "");
    }

    // A native install that the check after it could not prove: the installer
    // finished, and the report says indeterminate and not healthy.
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task StartupClearsAFinishedNativeDeployment(bool reported)
    {
        InstallManagedPayload();
        store.Commit();
        Reconciliation stuck = await StuckDeploymentAsync(store.Open);
        if (reported)
        {
            await stuck.Records.CreateTerminalReportOnceAsync(stuck.IndeterminateReport);
        }

        Assert.True(await stuck.Reconciler.TryReconcileAsync(stuck.Enrollment, CancellationToken.None));

        Assert.False(File.Exists(stuck.Paths.InFlightPath));
        Assert.False(Directory.Exists(stuck.StagingDirectory));
        string report = await File.ReadAllTextAsync(Assert.Single(Directory.GetFiles(stuck.Paths.ReportDirectory)));
        // A recorded observation is never rewritten.
        Assert.Contains(reported ? "Indeterminate" : "Succeeded", report, StringComparison.Ordinal);
        Assert.Contains("startup-target-reconciled",
            await File.ReadAllTextAsync(Assert.Single(Directory.GetFiles(stuck.Paths.JournalDirectory))), StringComparison.Ordinal);
    }

    [Theory]
    [InlineData("service-changed")]
    [InlineData("agent-changed")]
    [InlineData("next-started")]
    [InlineData("next-selected")]
    [InlineData("retired")]
    [InlineData("service-elsewhere")]
    [InlineData("other-build")]
    public async Task StartupKeepsAnUnprovenNativeDeploymentUnresolved(string damage)
    {
        InstallManagedPayload();
        store.Commit(damage == "other-build" ? "65535.1.2.1" : TargetVersion);
        string command = store.ServiceCommand;
        switch (damage)
        {
            case "service-changed" or "agent-changed": Damage(damage); break;
            case "service-elsewhere": command = $"\"{Path.Combine(root, ManagedService)}\""; break;
            case "other-build": break;
            default: Interrupt(damage); break;
        }

        Reconciliation stuck = await StuckDeploymentAsync(() => store.Open(() => command));
        await stuck.Records.CreateTerminalReportOnceAsync(stuck.IndeterminateReport);

        Assert.False(await stuck.Reconciler.TryReconcileAsync(stuck.Enrollment, CancellationToken.None));
        Assert.True(File.Exists(stuck.Paths.InFlightPath));
    }

    // The recorded report still blocks when it is not that observation, and for
    // a managed installation exactly as before.
    [Theory]
    [InlineData("managed")]
    [InlineData("healthy-report")]
    [InlineData("other-installer")]
    [InlineData("rolled-back-report")]
    public async Task StartupKeepsAnotherRecordedReportBlocking(string report)
    {
        InstallManagedPayload();
        store.Commit();
        Reconciliation stuck = await StuckDeploymentAsync(report == "managed" ? () => null : store.Open);
        BrokerTerminalReport recorded = report switch
        {
            "managed" => stuck.IndeterminateReport,
            "healthy-report" => stuck.IndeterminateReport with { ServiceHealthy = true },
            "other-installer" => stuck.IndeterminateReport with { PackageSha256 = new string('9', 64) },
            "rolled-back-report" => stuck.IndeterminateReport with { Disposition = BrokerDeploymentDisposition.RolledBack },
            _ => throw new InvalidOperationException("Unknown report."),
        };
        await stuck.Records.CreateTerminalReportOnceAsync(recorded);

        Assert.False(await stuck.Reconciler.TryReconcileAsync(stuck.Enrollment, CancellationToken.None));
        Assert.True(File.Exists(stuck.Paths.InFlightPath));
    }

    // The installer failed and the state before it is installed. Without a report
    // that proven rollback resolves; a recorded one is kept and still blocks,
    // because only a finished installer lets the native rule replace it.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task StartupKeepsAReportedNativeRollbackBlocking(bool reported)
    {
        InstallManagedPayload();
        store.Commit();
        Reconciliation stuck = await StuckDeploymentAsync(
            store.Open, before: await ReadAsync(store.Open), target: "65535.1.3.0", installerExitCode: 1);
        if (reported)
        {
            await stuck.Records.CreateTerminalReportOnceAsync(stuck.IndeterminateReport);
        }

        Assert.Equal(!reported, await stuck.Reconciler.TryReconcileAsync(stuck.Enrollment, CancellationToken.None));
        Assert.Equal(reported, File.Exists(stuck.Paths.InFlightPath));
    }

    public void Dispose()
    {
        store.Dispose();
        if (Directory.Exists(root))
        {
            Directory.Delete(root, recursive: true);
        }
    }

    private static string ManagedCommand => $"\"{WindowsBrokerServiceHealthProbe.ExpectedExecutablePath}\"";

    private static BrokerServiceConfigurationEvidence Evidence(string command) => new(
        Exists: true,
        IsRunning: true,
        ServiceType: BrokerServiceConfigurationPolicy.Win32OwnProcess,
        StartType: BrokerServiceConfigurationPolicy.AutoStart,
        BinaryPath: command,
        StartName: "LocalSystem",
        ProgramFilesDirectoryExists: true,
        InstallDirectoryExists: true,
        ExecutableExists: true,
        ProgramFilesDirectoryIsReparsePoint: false,
        InstallDirectoryIsReparsePoint: false,
        ExecutableIsReparsePoint: false)
    {
        ProcessId = 4242,
    };

    private Task<BrokerServiceObservation> ObserveAsync(BrokerServiceConfigurationEvidence evidence) =>
        new WindowsBrokerServiceHealthProbe(() => evidence, store.Open).ObserveAsync(CancellationToken.None);

    private WindowsBrokerInstalledStateVerifier Verifier(
        Func<WindowsNativeSelectedAgent?> openNative, Action? observing = null) =>
        new(new HealthyProbe(observing), InstallDirectory, openNative, TimeSpan.Zero, TimeSpan.Zero);

    private Task<BrokerInstalledState> ReadAsync(Func<WindowsNativeSelectedAgent?> openNative) =>
        Verifier(openNative).ReadBeforeInstallAsync(CancellationToken.None);

    private Task<BrokerPostInstallVerification> VerifyAsync(
        BrokerInstalledState before, Func<WindowsNativeSelectedAgent?> openNative) =>
        Verifier(openNative).VerifyCurrentStateAsync(before, TargetVersion, TargetRevision, CancellationToken.None);

    // Copies of this assembly, whose product version the project sets to the
    // target build.
    private void InstallManagedPayload()
    {
        string source = typeof(NativeSelectionTests).Assembly.Location;
        Assert.Equal($"{TargetVersion}+{TargetRevision}", FileVersionInfo.GetVersionInfo(source).ProductVersion);
        InstallManagedPayload(source);
    }

    private void InstallManagedPayload(string source)
    {
        Directory.CreateDirectory(InstallDirectory);
        foreach (string name in WindowsBrokerInstalledStateVerifier.ProtectedPayloadRelativePaths)
        {
            File.Copy(source, Path.Combine(InstallDirectory, name));
        }
    }

    // The hash every enrolled broker already records for a managed payload.
    private string ExpectedManagedHash() => PayloadHash([]);

    private string ExpectedNativeHash() => PayloadHash(System.Text.Encoding.UTF8.GetBytes(
        $"native\0{FileHash(Path.Combine(store.EpochDirectory, "package.bin"))}\0"
        + $"OpenBlade.Service.exe\0{FileHash(store.ServicePath)}\0"
        + $"OpenBlade.SessionAgent.exe\0{FileHash(store.AgentPath)}\0"));

    private static string FileHash(string path) =>
        Convert.ToHexStringLower(System.Security.Cryptography.SHA256.HashData(File.ReadAllBytes(path)));

    private string PayloadHash(byte[] native)
    {
        using MemoryStream payload = new();
        foreach (string name in WindowsBrokerInstalledStateVerifier.ProtectedPayloadRelativePaths)
        {
            payload.Write(System.Text.Encoding.UTF8.GetBytes(name + "\0"));
            payload.Write(File.ReadAllBytes(Path.Combine(InstallDirectory, name)));
        }

        payload.Write(native);
        return Convert.ToHexStringLower(System.Security.Cryptography.SHA256.HashData(payload.ToArray()));
    }

    private void Damage(string damage)
    {
        switch (damage)
        {
            case "service-changed": Flip(store.ServicePath); break;
            case "service-missing": File.Delete(store.ServicePath); break;
            case "agent-changed": Flip(store.AgentPath); break;
            case "extra-image": File.WriteAllBytes(store.ImagePath("version.dll"), [1]); break;
            case "package-changed": Flip(Path.Combine(store.EpochDirectory, "package.bin")); break;
            default: throw new InvalidOperationException("Unknown damage.");
        }
    }

    private void Interrupt(string stage)
    {
        switch (stage)
        {
            case "next-started": store.BeginNext(selected: false); break;
            case "next-selected": store.BeginNext(selected: true); break;
            case "retirement-started": store.Select(NativeEpochPhase.Retired, interrupted: true); break;
            case "retired": store.Select(NativeEpochPhase.Retired); break;
            case "unresolved": store.Select(NativeEpochPhase.Unresolved); break;
            default: throw new InvalidOperationException("Unknown stage.");
        }
    }

    private static void Flip(string path)
    {
        byte[] bytes = File.ReadAllBytes(path);
        bytes[^2] ^= 1;
        File.WriteAllBytes(path, bytes);
    }

    // A deployment whose installer ended, checked by the real verifier and the
    // real probe over the fixtures.
    private async Task<Reconciliation> StuckDeploymentAsync(Func<WindowsNativeSelectedAgent?> openNative,
        BrokerInstalledState? before = null, string target = TargetVersion, int installerExitCode = 0)
    {
        before ??= new BrokerInstalledState("65535.1.1.0", "65535.1.1.0+" + new string('c', 40), new string('b', 64));
        BrokerPaths paths = BrokerPaths.CreateForTests(Path.Combine(root, "broker"));
        BrokerInFlightStore inFlight = new(paths);
        BrokerDurableRecordStore records = new(paths);
        BrokerEnrollment enrollment = BrokerEnrollmentTests.CreateEnrollment();
        Guid request = Guid.NewGuid();
        DateTimeOffset now = new(2026, 12, 23, 0, 0, 0, TimeSpan.Zero);
        await inFlight.CreateOnceAsync(request, now);
        inFlight.BindPreviousState(request, before, now.AddSeconds(1));
        inFlight.BindRelease(request, new string('c', 64), target, TargetRevision,
            new string('e', 64), new string('f', 64), 1, now.AddSeconds(2));
        inFlight.BindInstallerProcess(request, 4242, now.AddSeconds(3));
        inFlight.BindInstallerResult(request, installerExitCode, now.AddSeconds(4));
        string staging = paths.CreateRequestStagingDirectory(request);
        BrokerInFlightDeployment state = Assert.IsType<BrokerInFlightDeployment>(await inFlight.LoadAsync());
        BrokerTerminalReport report = new(1, request, enrollment.InstallationId, 1, enrollment.DeploymentPolicyId,
            BrokerDeploymentDisposition.Indeterminate, state.ManifestSha256!, state.SigningKeyId!, state.InstallerSha256!,
            state.PreviousVersion!, state.TargetVersion!, installerExitCode, false, now.AddSeconds(30));
        WindowsBrokerServiceHealthProbe probe = new(
            () =>
            {
                using WindowsNativeSelectedAgent? native = openNative();
                return Evidence(native is null ? ManagedCommand : store.ServiceCommand);
            },
            _ => openNative());
        BrokerStartupReconciler reconciler = new(inFlight, new GoneInstaller(),
            new WindowsBrokerInstalledStateVerifier(probe, InstallDirectory, openNative, TimeSpan.Zero, TimeSpan.Zero),
            records, paths, TimeProvider.System, NullLogger<BrokerStartupReconciler>.Instance);
        return new(reconciler, paths, records, staging, enrollment, report);
    }

    private sealed record Reconciliation(
        BrokerStartupReconciler Reconciler,
        BrokerPaths Paths,
        BrokerDurableRecordStore Records,
        string StagingDirectory,
        BrokerEnrollment Enrollment,
        BrokerTerminalReport IndeterminateReport);

    private sealed class GoneInstaller : IBrokerRecordedInstallerProcessInspector
    {
        public Task<BrokerRecordedInstallerProcessStatus> InspectAsync(
            BrokerInFlightDeployment state, CancellationToken cancellationToken) =>
            Task.FromResult(BrokerRecordedInstallerProcessStatus.NotRunning);
    }

    private sealed class HealthyProbe(Action? observing) : IBrokerServiceHealthProbe
    {
        public Task<BrokerServiceObservation> ObserveAsync(CancellationToken cancellationToken)
        {
            observing?.Invoke();
            return Task.FromResult(BrokerServiceObservation.Healthy);
        }
    }
}
