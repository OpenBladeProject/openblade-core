using System.Diagnostics;
using OpenBlade.FirmwareSmoke;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.FirmwareSmoke.Tests;

// The versions and sizes in a snapshot belong to the build that runs. Private
// fixtures only: no installed file, store or service is read.
public sealed class InstalledComponentTests : IDisposable
{
    private const string Service = "OpenBlade.Service.exe", Agent = "OpenBlade.SessionAgent.exe", Tray = "OpenBlade.Tray.exe";
    private readonly string installDirectory = Directory.CreateTempSubdirectory("OpenBlade.FirmwareSmoke.Tests-").FullName;
    private readonly CommittedNativeStore store = new();
    private readonly InstalledComponent[] managed;

    public InstalledComponentTests()
    {
        string source = typeof(InstalledComponentTests).Assembly.Location;
        string? version = FileVersionInfo.GetVersionInfo(source).ProductVersion;
        long length = new FileInfo(source).Length;
        foreach (string name in new[] { Service, Agent, Tray })
        {
            File.Copy(source, Path.Combine(installDirectory, name));
        }

        managed = [new(Service, version, length), new(Agent, version, length), new(Tray, version, length)];
    }

    [Fact]
    public void ManagedBackendReportsTheInstalledFiles()
    {
        Assert.NotNull(managed[0].ProductVersion);
        Assert.Equal(managed, Read(() => null));

        File.Delete(Path.Combine(installDirectory, Agent));
        Assert.Equal([managed[0], new(Agent, null, null), managed[2]], Read(() => null));
    }

    [Fact]
    public void NativeSelectionReportsItsVerifiedImagesAndTheInstalledTray()
    {
        store.Commit();
        string version = $"{CommittedNativeStore.LocalDevVersion}+{CommittedNativeStore.Revision}";

        Assert.Equal(
            [
                new(Service, version, new FileInfo(store.ServicePath).Length),
                new(Agent, version, new FileInfo(store.AgentPath).Length),
                managed[2],
            ],
            Read(store.Open));
    }

    // The managed files must not stand in for a native build that cannot be
    // verified: HyperBoost validation compares this version with its own.
    [Theory]
    [InlineData("service-changed")]
    [InlineData("agent-changed")]
    [InlineData("next-started")]
    [InlineData("changes-during-read")]
    public void UnverifiedNativeSelectionReportsNoVersion(string damage)
    {
        store.Commit();
        Func<WindowsNativeSelectedAgent?> open = store.Open;
        switch (damage)
        {
            case "service-changed": File.AppendAllText(store.ServicePath, "x"); break;
            case "agent-changed": File.AppendAllText(store.AgentPath, "x"); break;
            case "next-started": store.BeginNext(selected: false); break;
            case "changes-during-read":
                open = () =>
                {
                    WindowsNativeSelectedAgent? opened = store.Open();
                    store.Commit();
                    return opened;
                };
                break;
        }

        Assert.Equal([new(Service, null, null), new(Agent, null, null), managed[2]], Read(open));
    }

    private IReadOnlyList<InstalledComponent> Read(Func<WindowsNativeSelectedAgent?> openNative) =>
        FirmwareSmokeSnapshotCollector.ReadInstalledComponents(installDirectory, openNative);

    public void Dispose()
    {
        store.Dispose();
        Directory.Delete(installDirectory, recursive: true);
    }
}
