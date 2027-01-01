using System.ComponentModel;
using System.Diagnostics;
using System.Text.Json;
using Microsoft.Win32.SafeHandles;
using OpenBlade.Setup;

namespace OpenBlade.Setup.Tests;

public sealed class SetupGuardianQuiescenceGuardTests
{
    private static SetupPaths Paths(string root) => SetupPaths.Create(
        Path.Combine(root, "Programs"), Path.Combine(root, "Data"), Path.Combine(root, "User"), Path.Combine(root, "Startup"));

    [Fact]
    public void MissingMarkerAndNoHelperPermitInitialInstallation()
    {
        var paths = Paths(Path.Combine(Path.GetTempPath(), "ob-guard-absent"));
        var processes = new Processes([]);
        new SetupGuardianQuiescenceGuard(paths, processes, _ => throw new FileNotFoundException()).EnsureClear();
        Assert.Equal(1, processes.Enumerations);
        Assert.Equal(0, processes.Signals);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void PendingMarkerOrUnreadableEvidenceRefuses(bool inaccessible)
    {
        var paths = Paths(Path.Combine(Path.GetTempPath(), "ob-guard-pending"));
        FileAttributes Read(string path)
        {
            if (path.EndsWith("pending.json", StringComparison.Ordinal))
            {
                if (inaccessible) { throw new UnauthorizedAccessException("synthetic evidence access failure"); }
                return FileAttributes.Normal;
            }
            return FileAttributes.Directory;
        }
        var processes = new Processes([]);
        Assert.Throws<InvalidOperationException>(() =>
            new SetupGuardianQuiescenceGuard(paths, processes, Read).EnsureClear());
        Assert.Equal(0, processes.Signals);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void InstalledOrRollbackHelperBlocksWithoutSignalling(bool rollback)
    {
        var paths = Paths(Path.Combine(Path.GetTempPath(), "ob-guard-running"));
        string directory = rollback
            ? Path.Combine(paths.ProgramFilesRoot, "OpenBlade.rollback." + new string('a', 32))
            : paths.InstallDirectory;
        var process = new ObservedProcess(() => Path.Combine(directory, "OpenBlade.FanStop.Guardian.exe"));
        var processes = new Processes([process]);
        Assert.Throws<InvalidOperationException>(() =>
            new SetupGuardianQuiescenceGuard(paths, processes, _ => throw new FileNotFoundException()).EnsureClear());
        Assert.True(process.Disposed);
        Assert.Equal(0, process.Waits);
        Assert.Equal(0, processes.Signals);
    }

    [Theory]
    [InlineData("OpenBlade.NativeEpochs")]
    [InlineData("openblade.nativeepochs")]
    public void EpochHelperBlocksWithoutSignalling(string store)
    {
        var paths = Paths(Path.Combine(Path.GetTempPath(), "ob-guard-epoch"));
        var process = new ObservedProcess(() => Path.Combine(
            paths.MachineDataRoot, store, new string('a', 32), "app", "OpenBlade.FanStop.Guardian.exe"));
        var processes = new Processes([process]);
        var error = Assert.Throws<InvalidOperationException>(() =>
            new SetupGuardianQuiescenceGuard(paths, processes, _ => throw new FileNotFoundException()).EnsureClear());
        Assert.Contains("still running", error.Message, StringComparison.Ordinal);
        Assert.True(process.Disposed);
        Assert.Equal(0, process.Waits);
        Assert.Equal(0, processes.Signals);
    }

    [Fact]
    public void UnreadableProcessIdentityBlocksAndDisposesEveryObservation()
    {
        var paths = Paths(Path.Combine(Path.GetTempPath(), "ob-guard-identity"));
        var unreadable = new ObservedProcess(() => throw new Win32Exception(5));
        var other = new ObservedProcess(() => Path.Combine(Path.GetTempPath(), "Other", "OpenBlade.FanStop.Guardian.exe"));
        Assert.Throws<InvalidOperationException>(() =>
            new SetupGuardianQuiescenceGuard(paths, new Processes([unreadable, other]),
                _ => throw new FileNotFoundException()).EnsureClear());
        Assert.True(unreadable.Disposed);
        Assert.True(other.Disposed);
    }

    // What Setup asks before it starts the installed Service again. Only a
    // guardian under an open reservation can still own the fans, and whatever
    // cannot be read may be one.
    [Theory]
    [InlineData("none", "installed", false)]
    [InlineData("none", "unreadable", false)]
    [InlineData("open", "none", false)]
    [InlineData("open", "other", false)]
    [InlineData("open", "installed", true)]
    [InlineData("open", "unreadable", true)]
    [InlineData("unreadable", "none", true)]
    public void OnlyAGuardianUnderAnOpenReservationMayOwnTheFans(string reservation, string process, bool refused)
    {
        var paths = Paths(Path.Combine(Path.GetTempPath(), "ob-guard-owner"));
        const string image = "OpenBlade.FanStop.Guardian.exe";
        ObservedProcess? guardian = process == "none" ? null : new(() => process == "unreadable" ? throw new Win32Exception(5)
            : Path.Combine(process == "other" ? Path.GetTempPath() : paths.InstallDirectory, image));
        var guard = new SetupGuardianQuiescenceGuard(paths, new Processes(guardian is null ? [] : [guardian]), path => reservation switch
        {
            "none" => throw new FileNotFoundException(),
            "unreadable" => throw new UnauthorizedAccessException(),
            _ => path.EndsWith("pending.json", StringComparison.Ordinal) ? FileAttributes.Normal : FileAttributes.Directory,
        });

        if (refused) { Assert.Throws<InvalidOperationException>(guard.EnsureNoFanOwner); } else { guard.EnsureNoFanOwner(); }

        Assert.Equal(reservation == "open", guardian?.Disposed ?? reservation == "open");
    }

    // Windows lists it and it ends before Setup looks at it. The path of a
    // process that is gone cannot be read, which would block otherwise.
    [Fact]
    public void HelperThatEndedAfterItWasListedDoesNotBlock()
    {
        var paths = Paths(Path.Combine(Path.GetTempPath(), "ob-guard-ended"));
        var ended = new ObservedProcess(() => null) { Ended = true };
        new SetupGuardianQuiescenceGuard(paths, new Processes([ended]), _ => throw new FileNotFoundException()).EnsureClear();
        Assert.True(ended.Disposed);
        Assert.Equal(0, ended.Waits);
        var unidentified = new ObservedProcess(() => null);
        Assert.Throws<InvalidOperationException>(() =>
            new SetupGuardianQuiescenceGuard(paths, new Processes([ended, unidentified]), _ => throw new FileNotFoundException()).EnsureClear());
    }

    // It ends after Setup saw it alive: before the path is read, and while it
    // is read, which then fails.
    [Theory]
    [InlineData(2, false)]
    [InlineData(3, true)]
    public void HelperThatEndsWhileSetupReadsItsPathDoesNotBlock(int endedAtCheck, bool readFails)
    {
        var paths = Paths(Path.Combine(Path.GetTempPath(), "ob-guard-ending"));
        string helper = Path.Combine(paths.InstallDirectory, "OpenBlade.FanStop.Guardian.exe");
        var native = new Native { Exited = check => check >= endedAtCheck, Image = () => readFails ? throw new Win32Exception(31) : helper };
        Guard(paths, native, out _).EnsureClear();
        Assert.Equal((endedAtCheck, readFails ? 1 : 0), (native.ExitChecks, native.ImageReads));
        // The same failed read of a process that stays is refused.
        native = new Native { Image = () => readFails ? throw new Win32Exception(31) : "" };
        Assert.Throws<InvalidOperationException>(() => Guard(paths, native, out _).EnsureClear());
    }

    // Setup asks Windows whether a guardian ended, and Windows does not say.
    [Fact]
    public async Task ProcessThatCannotBeOpenedIsRefusedAfterEveryLook()
    {
        var paths = Paths(Path.Combine(Path.GetTempPath(), "ob-guard-denied"));
        var native = new Native { OpenFailure = new Win32Exception(5) };
        var guard = Guard(paths, native, out var processes);
        Assert.IsType<Win32Exception>(Assert.Throws<InvalidOperationException>(guard.EnsureClear).InnerException);
        var platform = WindowsSetupPlatformTestFactory.Create(paths: paths, serviceControl: new ServiceExitControl(SetupServiceState.Stopped),
            guardianQuiescenceGuard: guard, guardianExitTimeout: TimeSpan.FromMilliseconds(450));

        var refusal = await Assert.ThrowsAsync<InvalidOperationException>(() => platform.PrepareServiceForInstallAsync(CancellationToken.None));

        Assert.IsType<Win32Exception>(refusal.InnerException);
        // One look above, one at the stop, and more while it waits.
        Assert.True(processes.Enumerations >= 3);
        Assert.Equal(0, native.ExitChecks);
    }

    // The product's own limit, which the other tests shorten.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task SetupWaitsTenSecondsForAGuardianThatStays(bool uninstall)
    {
        var paths = Paths(Path.Combine(Path.GetTempPath(), "ob-guard-limit"));
        var guard = Guard(paths, new Native { Image = () => Path.Combine(paths.InstallDirectory, "OpenBlade.FanStop.Guardian.exe") }, out _);
        var service = new ServiceExitControl(SetupServiceState.Stopped);
        var platform = WindowsSetupPlatformTestFactory.Create(paths: paths, serviceControl: service, guardianQuiescenceGuard: guard);
        Task Run(CancellationToken token) => uninstall ? platform.RemoveServiceAsync(token) : platform.PrepareServiceForInstallAsync(token);
        var clock = Stopwatch.StartNew();

        await Assert.ThrowsAsync<InvalidOperationException>(() => Run(CancellationToken.None));

        Assert.InRange(clock.Elapsed, TimeSpan.FromSeconds(9.9), TimeSpan.FromSeconds(20));
        using var cancellation = new CancellationTokenSource(TimeSpan.FromMilliseconds(350));
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => Run(cancellation.Token));
        Assert.False(service.Deleted);
    }

    // A registration that is gone after the stop needs no wait, but a look.
    [Fact]
    public async Task UninstallWithoutAServiceStillRefusesAGuardian()
    {
        var paths = Paths(Path.Combine(Path.GetTempPath(), "ob-guard-unregistered"));
        var guard = Guard(paths, new Native { Image = () => Path.Combine(paths.InstallDirectory, "OpenBlade.FanStop.Guardian.exe") }, out var processes);
        var platform = WindowsSetupPlatformTestFactory.Create(paths: paths, serviceControl: new ServiceExitControl(null), guardianQuiescenceGuard: guard);

        await Assert.ThrowsAsync<InvalidOperationException>(() => platform.RemoveServiceAsync(CancellationToken.None));

        Assert.Equal(1, processes.Enumerations);
    }

    // The text that the managed Service writes, which the native one has to match.
    [Fact]
    public void ReservationIsTheRunningServicesOnlyWhenNumberAndStartAgree()
    {
        DirectoryInfo directory = Directory.CreateTempSubdirectory("ob-setup-reservation-");
        try
        {
            var paths = Paths(directory.FullName);
            string pending = Path.Combine(paths.MachineDataDirectory, "FanStopGuardian", "pending.json");
            Directory.CreateDirectory(Path.GetDirectoryName(pending)!);
            using var vectors = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "fan-stop-reservation-vectors.json")));
            File.WriteAllText(pending, vectors.RootElement.GetProperty("encode")[0].GetProperty("text").GetString());

            Guard(123, 456).EnsureNoForeignReservation(123);

            foreach (var (listed, started, asked) in new (int, long?, int?)[] { (124, 456, 124), (123, 457, 123), (123, null, 123), (123, 456, null) })
            { Assert.Throws<InvalidOperationException>(() => Guard(listed, started).EnsureNoForeignReservation(asked)); }
            File.Delete(pending);
            Guard(123, 456).EnsureNoForeignReservation(null);
            // Not even a file: Setup cannot read it, and it still blocks.
            Directory.CreateDirectory(pending);
            Assert.Throws<InvalidOperationException>(() => Guard(123, 456).EnsureNoForeignReservation(123));

            SetupGuardianQuiescenceGuard Guard(int id, long? ticks) => new(paths,
                new ServiceExitProcesses(new ServiceExitProcess("") { Id = id, StartTimeUtc = ticks is { } start ? new DateTime(start, DateTimeKind.Utc) : null }),
                File.GetAttributes);
        }
        finally { directory.Delete(recursive: true); }
    }

    // A running Service ends its own guardian when Setup stops it.
    [Theory]
    [InlineData(SetupServiceState.Running, false)]
    [InlineData(SetupServiceState.Stopped, true)]
    [InlineData(null, true)]
    public async Task OnlyAGuardianWithoutARunningServiceIsStranded(SetupServiceState? service, bool refused)
    {
        var paths = Paths(Path.Combine(Path.GetTempPath(), "ob-guard-stranded"));
        var helper = new ObservedProcess(() => Path.Combine(paths.InstallDirectory, "OpenBlade.FanStop.Guardian.exe"));
        var platform = WindowsSetupPlatformTestFactory.Create(paths: paths, serviceControl: new ServiceExitControl(service),
            guardianQuiescenceGuard: new SetupGuardianQuiescenceGuard(paths, new Processes([helper]), _ => throw new FileNotFoundException()));

        var refusal = await Record.ExceptionAsync(() => platform.RequireNoStrandedGuardianAsync(CancellationToken.None));

        Assert.Equal(refused, refusal is InvalidOperationException);
        Assert.Equal(refused, helper.Disposed);
    }

    // After its Service stopped, a guardian gets a limited time to end.
    [Theory]
    [InlineData(0, 1)]
    [InlineData(null, 3)]
    public async Task SetupWaitsForTheGuardianOfAStoppedService(int? seconds, int looks)
    {
        var paths = Paths(Path.Combine(Path.GetTempPath(), "ob-guard-wait"));
        int seen = 0;
        string helper = Path.Combine(paths.InstallDirectory, "OpenBlade.FanStop.Guardian.exe");
        // The third look finds a guardian of another installation, which does not block.
        var process = new ObservedProcess(() => ++seen < 3 ? helper : Path.Combine(paths.ProgramFilesRoot, "Other", "OpenBlade.FanStop.Guardian.exe"));
        var service = new ServiceExitControl(SetupServiceState.Stopped);
        var platform = WindowsSetupPlatformTestFactory.Create(paths: paths, serviceControl: service,
            guardianQuiescenceGuard: new SetupGuardianQuiescenceGuard(paths, new Processes([process]), _ => throw new FileNotFoundException()),
            guardianExitTimeout: seconds is { } limit ? TimeSpan.FromSeconds(limit) : null);

        var refusal = await Record.ExceptionAsync(() => platform.PrepareServiceForInstallAsync(CancellationToken.None));

        Assert.Equal(seconds is not null, refusal is InvalidOperationException);
        Assert.Equal(looks, seen);
        Assert.Equal(0, process.Waits);
    }

    [Theory]
    [InlineData("Other")]
    [InlineData(@"Data\OpenBlade.NativeEpochs.old")]
    [InlineData(@"Programs\OpenBlade.old")]
    public void CoherentUnrelatedExecutableDoesNotBlockThisInstallation(string folder)
    {
        var paths = Paths(Path.Combine(Path.GetTempPath(), "ob-guard-other"));
        var other = new ObservedProcess(() => Path.Combine(
            Path.GetTempPath(), "ob-guard-other", folder, "OpenBlade.FanStop.Guardian.exe"));
        new SetupGuardianQuiescenceGuard(paths, new Processes([other]),
            _ => throw new FileNotFoundException()).EnsureClear();
        Assert.True(other.Disposed);
    }

    [Fact]
    public async Task BinaryRemovalAndPurgePreservePendingEvidence()
    {
        DirectoryInfo directory = Directory.CreateTempSubdirectory("ob-setup-guardian-");
        try
        {
            var paths = Paths(directory.FullName);
            Directory.CreateDirectory(paths.InstallDirectory);
            Directory.CreateDirectory(Path.Combine(paths.MachineDataDirectory, "FanStopGuardian"));
            string payload = Path.Combine(paths.InstallDirectory, "OpenBlade.FanStop.Guardian.exe");
            string pending = Path.Combine(paths.MachineDataDirectory, "FanStopGuardian", "pending.json");
            File.WriteAllText(payload, "fake payload");
            File.WriteAllText(pending, "unresolved");
            var platform = WindowsSetupPlatformTestFactory.Create(paths: paths,
                guardianQuiescenceGuard: new SetupGuardianQuiescenceGuard(paths, new Processes([]), File.GetAttributes));

            await Assert.ThrowsAsync<InvalidOperationException>(() => platform.RemoveBinariesAsync(CancellationToken.None));
            await Assert.ThrowsAsync<InvalidOperationException>(() => platform.RemoveDataAsync(CancellationToken.None));

            Assert.Equal("fake payload", File.ReadAllText(payload));
            Assert.Equal("unresolved", File.ReadAllText(pending));
        }
        finally
        {
            Assert.StartsWith(Path.GetFullPath(Path.GetTempPath()), directory.FullName, StringComparison.OrdinalIgnoreCase);
            directory.Delete(recursive: true);
        }
    }

    private static SetupGuardianQuiescenceGuard Guard(SetupPaths paths, Native native, out Processes processes)
    {
        processes = new Processes(() => [new RetainedSetupProcess(123, native)]);
        return new(paths, processes, _ => throw new FileNotFoundException());
    }

    // Scripted Windows calls under the product's own RetainedSetupProcess.
    private sealed class Native : ISetupProcessNativeOperations
    {
        internal Exception? OpenFailure { get; init; }
        // By the number of the check, from 1.
        internal Func<int, bool> Exited { get; init; } = _ => false;
        internal Func<string> Image { get; init; } = () => "";
        internal int ExitChecks { get; private set; }
        internal int ImageReads { get; private set; }
        public SafeProcessHandle? Open(int processId, uint desiredAccess) => OpenFailure is null ? new(new nint(12345), ownsHandle: false) : throw OpenFailure;
        public bool HasExited(SafeProcessHandle handle) => Exited(++ExitChecks);
        public string ExecutablePath(SafeProcessHandle handle) { ImageReads++; return Image(); }
        public DateTime StartTimeUtc(SafeProcessHandle handle) => throw new NotSupportedException();
        public Task WaitForExitAsync(SafeProcessHandle handle, CancellationToken cancellationToken) => throw new NotSupportedException();
    }

    private sealed class Processes(Func<IReadOnlyList<ISetupProcess>> observe) : ISetupProcessOperations
    {
        internal Processes(IReadOnlyList<ISetupProcess> observations) : this(() => observations) { }
        public ISetupProcess GetProcessById(int processId) => throw new NotSupportedException();
        internal int Enumerations { get; private set; }
        internal int Signals { get; private set; }
        public IReadOnlyList<ISetupProcess> GetProcessesByName(string processName)
        {
            Assert.Equal(SetupGuardianQuiescenceGuard.ProcessName, processName);
            Enumerations++;
            return observe();
        }
        public bool TrySignalEvent(string eventName) { Signals++; return false; }
    }

    private sealed class ObservedProcess(Func<string?> executable) : ISetupProcess
    {
        public int Id => 123;
        internal bool Ended { get; init; }
        public bool TryRetainLifetime() => !Ended;
        internal bool Disposed { get; private set; }
        internal int Waits { get; private set; }
        public string? ExecutablePath => executable();
        public DateTime? StartTimeUtc => throw new NotSupportedException();
        public Task WaitForExitAsync(CancellationToken cancellationToken) { Waits++; return Task.CompletedTask; }
        public void Dispose() => Disposed = true;
    }
}
