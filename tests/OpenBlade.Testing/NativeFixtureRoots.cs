using System.Collections.Concurrent;
using System.Runtime.Versioning;
using System.Security.AccessControl;
using System.Security.Principal;
using OpenBlade.NativeCustody;

namespace OpenBlade.Testing;

// Removes the private native epoch fixtures one test created, when it ends and
// also when it fails. A test class declares this as its first field and disposes
// it from Dispose. Only roots reported by this test's own creations are touched.
[SupportedOSPlatform("windows")]
internal sealed class NativeFixtureRoots : IDisposable
{
    private const string Prefix = "OpenBlade.NativeEpochFixture-";
    // Folders the product and the tests make beside a root, under its name.
    private static readonly string[] Siblings = ["", ".staging", ".abandoned", ".elsewhere", ".outside"];
    private readonly ConcurrentQueue<WindowsNativeEpochFiles> created = new();

    public NativeFixtureRoots() => WindowsNativeEpochFiles.FixtureCreatedForTests.Value = created.Enqueue;

    public void Dispose()
    {
        WindowsNativeEpochFiles.FixtureCreatedForTests.Value = null;
        var fixtures = created.ToArray();
        // Each still pins its directories, which would refuse the delete.
        foreach (var files in fixtures) { files.Dispose(); }
        var left = new List<Exception>();
        foreach (var files in fixtures)
        {
            // A store under the product's name belongs to the private computer that supplied it.
            if (!Path.GetFileName(files.Root).StartsWith(Prefix, StringComparison.Ordinal)) { continue; }
            foreach (string suffix in Siblings)
            {
                try { Remove(files.Root + suffix); }
                catch (Exception error) when (error is IOException or UnauthorizedAccessException) { left.Add(error); }
            }
        }
        if (left.Count > 0) { throw new AggregateException("A native fixture folder could not be removed.", left); }
    }

    internal static void Remove(string path)
    {
        var directory = new DirectoryInfo(path);
        for (int attempt = 0; ; attempt++)
        {
            directory.Refresh();
            if (!directory.Exists) { return; }
            try
            {
                Unlock(directory);
                directory.Delete(recursive: true);
                return;
            }
            catch (Exception error) when (attempt == 0 && error is IOException or UnauthorizedAccessException)
            {
                // Views a test did not dispose pin directories until they are finalized.
                GC.Collect();
                GC.WaitForPendingFinalizers();
            }
        }
    }

    // Tests deny access on purpose. The owner may always rewrite the rules.
    // A link is left alone: the delete removes it without entering it.
    private static void Unlock(DirectoryInfo directory)
    {
        if (directory.Attributes.HasFlag(FileAttributes.ReparsePoint)) { return; }
        using var identity = WindowsIdentity.GetCurrent();
        var security = new DirectorySecurity();
        security.SetAccessRuleProtection(true, false);
        security.AddAccessRule(new FileSystemAccessRule(identity.User!, FileSystemRights.FullControl,
            InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit, PropagationFlags.None, AccessControlType.Allow));
        directory.SetAccessControl(security);
        foreach (var file in directory.GetFiles())
        {
            if (file.Attributes.HasFlag(FileAttributes.ReparsePoint)) { continue; }
            var rules = new FileSecurity();
            rules.SetAccessRuleProtection(true, false);
            rules.AddAccessRule(new FileSystemAccessRule(identity.User!, FileSystemRights.FullControl, AccessControlType.Allow));
            file.SetAccessControl(rules);
            file.IsReadOnly = false;
        }
        foreach (var child in directory.GetDirectories()) { Unlock(child); }
    }
}
