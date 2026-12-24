using System.Globalization;
using System.Runtime.Versioning;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
using OpenBlade.NativeCustody;

namespace OpenBlade.Testing;

// The records and images of a selected native epoch that WindowsNativeSelectedAgent
// reads, in a private fixture. WindowsNativeSelectedAgentTests covers the reader over
// stores the real publisher wrote; this one serves tests that build without the
// native package test flavor. No installed store or service is read.
[SupportedOSPlatform("windows")]
internal sealed class CommittedNativeStore : IDisposable
{
    // Removes the store's folder also when a test left a view of it open.
    private readonly NativeFixtureRoots fixtures = new();
    internal static readonly string Revision = new('a', 40);
    internal const string LocalDevVersion = "65535.1.2.0";
    private static readonly string Installation = new('1', 32);
    private readonly WindowsNativeEpochFiles files = WindowsNativeEpochFiles.CreatePrivateFixture();
    private NativeEpochRecord? current;
    private long ordinal;

    internal string Root => files.Root;
    internal string EpochDirectory => Path.Combine(files.Root, current!.Epoch);
    internal string ServicePath => ImagePath("OpenBlade.Service.exe");
    internal string AgentPath => ImagePath("OpenBlade.SessionAgent.exe");
    internal string ServiceCommand => $"\"{ServicePath}\"";
    internal string ImagePath(string file) => Path.Combine(EpochDirectory, "app", file);

    // The epoch every read is meant to use, whichever command the caller passes.
    internal WindowsNativeSelectedAgent? Open(Func<string?> readServiceCommand) =>
        WindowsNativeSelectedAgent.Open(files.RetainView(), readServiceCommand);

    internal WindowsNativeSelectedAgent? Open() => Open(() => ServiceCommand);

    internal void Commit(string version = LocalDevVersion, string? revision = null, string serviceImage = "native service image")
    {
        string epoch = Guid.NewGuid().ToString("N");
        string directory = Path.Combine(files.Root, epoch), app = Path.Combine(directory, "app");
        foreach (string created in new[] { directory, app }) { Own(Directory.CreateDirectory(created)); }

        string id = new('b', 64);
        byte[] service = Encoding.UTF8.GetBytes(serviceImage), agent = "native session agent image"u8.ToArray();
        Write(Path.Combine(app, "OpenBlade.Service.exe"), service);
        Write(Path.Combine(app, "OpenBlade.SessionAgent.exe"), agent);
        ushort[] parts = [.. version.Split('.').Select(part => ushort.Parse(part, CultureInfo.InvariantCulture)), 0];
        byte[] roles = [.. "OpenBlade.WindowsNativeRoles\0v1\0win-x64\0"u8, .. Convert.FromHexString(revision ?? Revision),
            .. parts.Take(4).SelectMany(part => new[] { (byte)part, (byte)(part >> 8) }), .. new byte[64]];
        byte[] package = NativeCanonical.Lines("OpenBlade.NativePackage.v2", "LocalDev", Installation, "2", "3", "4", "5", "6",
            NativeCanonical.Digest(roles), Artifact(id + "-service", "service", service), Artifact(id + "-agent", "agent", agent), "10", "11");
        var origin = new NativeEpochRecord(NativeEpochPhase.Provisional, epoch, new string('0', 64), ++ordinal, Installation,
            NativeCanonical.Digest(package), new string('2', 32), id + "-service", id + "-agent", new string('0', 64), new string('3', 64));
        Write(Path.Combine(directory, "roles.bin"), roles);
        Write(Path.Combine(directory, "package.bin"), package);
        Write(Path.Combine(directory, "origin.bin"), origin.Encode());
        current = origin;
        Select(NativeEpochPhase.Committed);
    }

    // Moves the epoch to a phase as Setup does: its own record, then the
    // frontier, then the selection. A change that stopped before the last step
    // leaves the selection as it was.
    internal void Select(NativeEpochPhase phase, bool interrupted = false)
    {
        var next = current! with { Phase = phase, Readiness = new string(phase == NativeEpochPhase.Committed ? 'e' : '0', 64) };
        byte[] bytes = next.Encode();
        Write(Path.Combine(EpochDirectory, phase + ".bin"), bytes);
        Write(Path.Combine(files.Root, WindowsNativeEpochTransaction.FrontierName(next)), bytes);
        if (interrupted) { return; }
        Write(Path.Combine(files.Root, "current.bin"), bytes);
        current = next;
    }

    // Starts another epoch in the store without finishing it.
    internal void BeginNext(bool selected)
    {
        var next = current! with
        {
            Phase = NativeEpochPhase.Provisional,
            Epoch = Guid.NewGuid().ToString("N"),
            Ordinal = ++ordinal,
            Readiness = new string('0', 64),
        };
        byte[] bytes = next.Encode();
        Write(Path.Combine(files.Root, WindowsNativeEpochTransaction.FrontierName(next)), bytes);
        if (selected) { Write(Path.Combine(files.Root, "current.bin"), bytes); }
    }

    private static string Artifact(string id, string role, byte[] image) => Convert.ToBase64String(new NativeArtifact(
        id, role, "target", "source", "features", "compiler", "release", image.Length, NativeCanonical.Digest(image), "kernel32.dll", 2).Encode());

    // An elevated test token owns new objects as Administrators, which the
    // fixture's owner check refuses.
    private static SecurityIdentifier User => WindowsIdentity.GetCurrent().User!;

    private static void Own(DirectoryInfo directory)
    {
        var security = new DirectorySecurity();
        security.SetOwner(User);
        directory.SetAccessControl(security);
    }

    private static void Write(string path, byte[] bytes)
    {
        File.WriteAllBytes(path, bytes);
        var security = new FileSecurity();
        security.SetOwner(User);
        new FileInfo(path).SetAccessControl(security);
    }

    public void Dispose() => fixtures.Dispose();
}
