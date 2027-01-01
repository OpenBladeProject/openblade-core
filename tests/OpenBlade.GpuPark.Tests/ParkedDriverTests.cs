using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
using Microsoft.Win32;
using OpenBlade.Platform;

namespace OpenBlade.GpuPark.Tests;

/// <summary>
/// Installs the real driver on dummy devices, with the same code that parks a GPU. It changes drivers and
/// certificates, so it runs only on a throw-away GitHub machine (gpu-park-driver.yml). A dummy has no hardware
/// or firmware behind it: this cannot show that the power really goes off.
/// </summary>
public sealed class ParkedDriverTests
{
    private const string PackageVariable = "OPENBLADE_GPU_PARK_TEST_PACKAGE";

    private sealed class ThrowAwayMachineFactAttribute : FactAttribute
    {
        public ThrowAwayMachineFactAttribute()
        {
            if (Environment.GetEnvironmentVariable("GITHUB_ACTIONS") != "true"
                || string.IsNullOrEmpty(Environment.GetEnvironmentVariable(PackageVariable)))
            {
                Skip = "Changes drivers. It runs only in the gpu-park-driver workflow.";
            }
        }
    }

    [ThrowAwayMachineFact]
    public void TrialAndParking_ReplaceTheDriverAndPutEverythingBack()
    {
        // The workflow prints it.
        using var log = new TextWriterTraceListener(
            Path.Combine(Environment.GetEnvironmentVariable("RUNNER_TEMP")!, "gpu-park.log"))
        {
            TraceOutputOptions = TraceOptions.DateTime,
        };
        Trace.Listeners.Add(log);
        Trace.AutoFlush = true;
        string data = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData), "OpenBlade");
        var security = new DirectorySecurity();
        security.SetSecurityDescriptorSddlForm("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
        new DirectoryInfo(data).Create(security);

        string audio = CreateDummy(@"ROOT\OpenBladeParkAudio", "0403");
        string gpu = CreateDummy(@"ROOT\OpenBladeParkGpu", "0300");
        var platform = new DummyPlatform(new GpuParkLocations(
            Environment.GetEnvironmentVariable(PackageVariable)!, GpuParkStore.DefaultDirectory,
            Path.Combine(Environment.SystemDirectory, "whoami.exe"), DummyDevice.Prefix));
        var store = new GpuParkStore(GpuParkStore.DefaultDirectory);
        GpuParkOperation Create() => new(platform, store, "umbus");

        IReadOnlyList<GpuParkFunction> card = platform.FindCard();
        Assert.Equal([audio, gpu], card.Select(function => function.InstanceId), StringComparer.OrdinalIgnoreCase);
        Assert.Equal(GpuParkInstallResult.Failed, DeviceNodes.Install(@"ROOT\OpenBladeParkGpu",
            Path.Combine(Environment.GetEnvironmentVariable(PackageVariable)!, "OpenBladeGpuPark.inf"), TimeSpan.FromMinutes(1)));
        Assert.Empty(platform.FindParkedPackages());
        Trace.TraceInformation("Before: {0} | {1}", platform.Describe(audio), platform.Describe(gpu));

        // The driver keeps a GPU on for a while after Windows starts.
        while (Environment.TickCount64 < GpuParkOperation.MinimumUptime.TotalMilliseconds) { Thread.Sleep(1000); }

        Assert.Equal(GpuParkOutcome.TrialRequired, Create().Park());
        Assert.Equal(GpuParkOutcome.Completed, Create().Trial());
        AssertRestored();
        Assert.NotNull(store.Read().Trial);

        Assert.Equal(GpuParkOutcome.Completed, Create().Park());
        Assert.Equal(GpuParkPhase.Parked, store.Read().Journal?.Phase);
        Assert.All([audio, gpu], id =>
        {
            Assert.True(platform.RunsParkedDriver(id));
            Assert.Equal("WUDFRd", DeviceNodes.ReadString(id, DeviceNodes.Service));
            Assert.Equal(3, DeviceNodes.ReadPowerState(id));
            Assert.NotEmpty(platform.ReadD3ColdKeys(id));
        });
        Assert.True(GpuParkRestoreTask.Exists(GpuParkRestoreTask.Name));
        Assert.False(platform.HasCertificates());
        // The driver starts again although Windows no longer trusts its signature, as after a resume.
        foreach (string id in (string[])[audio, gpu])
        {
            using var restart = Process.Start(Path.Combine(Environment.SystemDirectory, "pnputil.exe"), ["/restart-device", id]);
            restart.WaitForExit();
            Assert.Equal(0, restart.ExitCode);
            Assert.True(SpinWait.SpinUntil(() => DeviceNodes.IsWorking(id) && platform.RunsParkedDriver(id)
                && platform.AcceptedPowerSettings(id) && DeviceNodes.ReadPowerState(id) == 3, TimeSpan.FromSeconds(30)),
                platform.Describe(id));
        }
        string[] parkedKeys = [.. platform.ReadD3ColdKeys(gpu)];
        Assert.Empty(platform.ReadD3ColdOffKeys(gpu));

        // As after a crash that also lost the record.
        store.DeleteJournal();
        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: true));
        AssertRestored();

        // The locks with their real names and owner: nobody else gets them, not even to bring the GPU back.
        using (OtherGpuTools.TryTake(TimeSpan.Zero, bringingBack: false))
        {
            bool? got = null;
            var other = new Thread(() =>
            {
                using OtherGpuTools? second = OtherGpuTools.TryTake(TimeSpan.Zero, bringingBack: true);
                got = second is not null;
            });
            other.Start();
            other.Join();
            Assert.False(got);
        }
        string lockFolder = Directory.CreateTempSubdirectory("openblade-park-lock-").FullName;
        using (FileStream? running = GpuParkLock.TryTake(lockFolder, TimeSpan.Zero))
        {
            Assert.NotNull(running);
            // Nobody else can even list the folder.
            var rights = new DirectoryInfo(Directory.GetDirectories(lockFolder).Single()).GetAccessControl();
            Assert.True(rights.AreAccessRulesProtected);
            Assert.Equal(["S-1-5-18", "S-1-5-32-544"], rights
                .GetAccessRules(true, true, typeof(System.Security.Principal.SecurityIdentifier))
                .Cast<System.Security.AccessControl.AuthorizationRule>().Select(rule => rule.IdentityReference.Value).Order());
        }
        using (FileStream? next = GpuParkLock.TryTake(lockFolder, TimeSpan.FromSeconds(1))) { Assert.NotNull(next); }

        // As on a laptop that does not wake up from the deepest sleep.
        SetD3Cold(0);
        Assert.Equal(GpuParkOutcome.Completed, Create().Park());
        Assert.Empty(platform.ReadD3ColdOffKeys(gpu));
        // As if a driver change had not returned: nothing touches the devices until Windows restarts.
        platform.BeginDriverCall();
        Assert.Equal(GpuParkOutcome.RestartRequired, Create().Restore(fromTask: false));
        Assert.All([audio, gpu], id => Assert.True(platform.RunsParkedDriver(id)));
        platform.EndDriverCall();
        // Someone who may read the folder must not stop the way back.
        Grant(FileSystemRights.ReadAndExecute);
        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: false));
        AssertRestored();
        Assert.NotNull(store.Read().Trial);
        Assert.Equal(parkedKeys, platform.ReadD3ColdOffKeys(gpu));
        SetD3Cold(null);

        Assert.Equal(GpuParkOutcome.Completed, Create().Park());
        // What Explorer does for a person who opens the folder and confirms.
        Grant(FileSystemRights.FullControl);
        Assert.False(WindowsGpuParkPlatform.AreRecordsProtected(GpuParkStore.DefaultDirectory));
        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: false));
        AssertRestored();
        Assert.True(WindowsGpuParkPlatform.AreRecordsProtected(GpuParkStore.DefaultDirectory));
        // Others could have written the trial, so it no longer counts.
        Assert.Equal(GpuParkOutcome.TrialRequired, Create().Park());
        Assert.False(platform.HasUnfinishedDriverCall());
        Assert.All([audio, gpu], id => Assert.Empty(platform.ReadD3ColdKeys(id)));

        // The firmware hides the audio device while the GPU is parked. That must not stop the way back.
        Assert.Equal(GpuParkOutcome.Completed, Create().Trial());
        Assert.Equal(GpuParkOutcome.Completed, Create().Park());
        Assert.Equal(GpuParkInstallResult.Done, platform.RemoveDevice(audio));
        Assert.False(platform.IsPresent(audio));
        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: false));
        Assert.Equal("umbus.inf", platform.ReadInf(gpu), ignoreCase: true);
        Assert.True(DeviceNodes.IsWorking(gpu));
        Assert.Empty(platform.FindParkedPackages());
        Assert.False(store.Read().OwnsGpu);
        Assert.False(platform.HasUnfinishedRestore());

        void SetD3Cold(int? value)
        {
            foreach (string path in parkedKeys)
            {
                using RegistryKey key = Registry.LocalMachine.CreateSubKey(
                    ($@"SYSTEM\CurrentControlSet\Enum\{gpu}\Device Parameters\" + path).TrimEnd('\\'));
                if (value is { } number) { key.SetValue("D3ColdSupported", number, RegistryValueKind.DWord); }
                else { key.DeleteValue("D3ColdSupported"); }
            }
        }

        static void Grant(FileSystemRights rights)
        {
            var records = new DirectoryInfo(GpuParkStore.DefaultDirectory);
            DirectorySecurity changed = records.GetAccessControl(AccessControlSections.Access);
            changed.AddAccessRule(new FileSystemAccessRule(new SecurityIdentifier(WellKnownSidType.BuiltinUsersSid, null), rights,
                InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit, PropagationFlags.None, AccessControlType.Allow));
            records.SetAccessControl(changed);
        }

        void AssertRestored()
        {
            Assert.All([audio, gpu], id =>
            {
                Assert.Equal("umbus.inf", DeviceNodes.ReadString(id, DeviceNodes.DriverInf), ignoreCase: true);
                Assert.True(DeviceNodes.IsWorking(id));
            });
            Assert.Empty(platform.FindParkedPackages());
            Assert.False(platform.HasCertificates());
            Assert.False(GpuParkRestoreTask.Exists(GpuParkRestoreTask.Name));
            Assert.False(store.Read().OwnsGpu);
        }
    }

    private static string CreateDummy(string hardwareId, string pciClass)
    {
        string id = DummyDevice.Create([hardwareId, $"{hardwareId}&CC_{pciClass}", @"root\umbus"],
            [$@"ROOT\OpenBladeParkTest&CC_{pciClass}", @"ROOT\OpenBladeParkTest"]);
        Assert.Equal(GpuParkInstallResult.Done, DeviceNodes.Install(hardwareId,
            Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Windows), "INF", "umbus.inf"), TimeSpan.FromMinutes(1)));
        return id;
    }

    /// <summary>The real driver handling, with the readings of a laptop that this machine is not.</summary>
    private sealed class DummyPlatform(GpuParkLocations locations) : WindowsGpuParkPlatform(locations)
    {
        private double energy = 60_000;
        private DateTimeOffset last = DateTimeOffset.UtcNow;

        public override bool IsSupportedLaptop() => true;
        public override string ReadBiosVersion() => "dummy";
        public override void WakeGpu(string gpuId) { }

        public override GpuParkBattery? ReadBattery()
        {
            DateTimeOffset now = DateTimeOffset.UtcNow;
            energy -= (FindParkedPackages().Count > 0 ? 6 : 20) * (now - last).TotalSeconds / 3.6;
            last = now;
            return new GpuParkBattery(true, energy, 80);
        }

        // The dummies hang off the root of the device tree, which never sleeps.
        public override int? ReadPowerState(string instanceId) =>
            instanceId.StartsWith(DummyDevice.Prefix, StringComparison.OrdinalIgnoreCase)
                ? base.ReadPowerState(instanceId) : 3;
    }

    private static class DummyDevice
    {
        internal const string Prefix = @"ROOT\OPENBLADEPARKTEST\";

        internal static string Create(string[] hardwareIds, string[] compatibleIds)
        {
            var system = new Guid("4d36e97d-e325-11ce-bfc1-08002be10318");
            nint set = SetupDiCreateDeviceInfoList(ref system, 0);
            var device = new DeviceNodes.DeviceInfo { Size = Marshal.SizeOf<DeviceNodes.DeviceInfo>() };
            byte[] hardware = Encoding.Unicode.GetBytes(string.Join('\0', hardwareIds) + "\0\0");
            byte[] compatible = Encoding.Unicode.GetBytes(string.Join('\0', compatibleIds) + "\0\0");
            var id = new StringBuilder(300);
            if (!SetupDiCreateDeviceInfoW(set, "OPENBLADEPARKTEST", ref system, null, 0, 1, ref device)
                || !SetupDiSetDeviceRegistryPropertyW(set, ref device, 1, hardware, (uint)hardware.Length)
                || !SetupDiSetDeviceRegistryPropertyW(set, ref device, 2, compatible, (uint)compatible.Length)
                || !SetupDiCallClassInstaller(0x19, set, ref device)
                || !SetupDiGetDeviceInstanceIdW(set, ref device, id, id.Capacity, 0)) { throw new Win32Exception(); }
            return id.ToString();
        }

        [DllImport("setupapi.dll", SetLastError = true)]
        private static extern nint SetupDiCreateDeviceInfoList(ref Guid deviceClass, nint window);
        [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool SetupDiCreateDeviceInfoW(nint set, string name, ref Guid deviceClass, string? description,
            nint window, uint flags, ref DeviceNodes.DeviceInfo device);
        [DllImport("setupapi.dll", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool SetupDiSetDeviceRegistryPropertyW(nint set, ref DeviceNodes.DeviceInfo device, uint property,
            byte[] value, uint size);
        [DllImport("setupapi.dll", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool SetupDiCallClassInstaller(uint function, nint set, ref DeviceNodes.DeviceInfo device);
        [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool SetupDiGetDeviceInstanceIdW(nint set, ref DeviceNodes.DeviceInfo device, StringBuilder id,
            int size, nint required);
    }
}
