using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment;

// LocalDev enrollment maintenance custody. Owner history lives in
// NativeOwnerCustody; this type only serializes enrollment changes with it.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public static class WindowsNativeTrustLifecycle
{
    // Keep the same exclusion as managed/native mailbox custody throughout
    // maintenance. A check-and-release permits a Service restart between file
    // replacements; enrollment is itself held by an authenticated managed run.
    public static IDisposable AcquireManagedEnrollmentChangeCustody()
    {
        var native = ManagedMailboxNativeCustody.Acquire(LocalDevNativePackageTrust.Default);
        IDisposable? legacy = null, managed = null;
        try
        {
            legacy = WindowsManagedMailboxRun.AcquireLegacyExclusion(native);
            managed = AcquireManagedEnrollmentChangeCustody(WindowsNativeEpochFiles.CreateOrOpenManagedHandoff(), native);
            return new CombinedLease(new ManagedMailboxStartup.Admission(null, managed, legacy), native);
        }
        catch { try { managed?.Dispose(); } finally { legacy?.Dispose(); native.Dispose(); } throw; }
    }
    private static readonly AsyncLocal<ManagedMailboxNativeCustody?> CurrentMaintenance = new();
    private sealed class CombinedLease : IDisposable
    {
        private readonly IDisposable managed;
        private readonly ManagedMailboxNativeCustody native;
        private readonly ManagedMailboxNativeCustody? prior;
        internal CombinedLease(IDisposable managed, ManagedMailboxNativeCustody native)
        { this.managed = managed; this.native = native; prior = CurrentMaintenance.Value; CurrentMaintenance.Value = native; }
        public void Dispose()
        {
            try { managed.Dispose(); }
            finally { CurrentMaintenance.Value = prior; native.Dispose(); }
        }
    }

    public static IDisposable AcquireFirstEnrollmentCustody()
    {
        // Program Files is a trusted creation anchor. This mutex serializes only
        // positively unenrolled creation; it does not claim the running default
        // managed Service's transport or replace any retained signed trust.
        var native = ManagedMailboxNativeCustody.Acquire(LocalDevNativePackageTrust.Default);
        WindowsNativeEpochFiles? files = null;
        try
        {
            native.RequireSafe();
            files = WindowsNativeEpochFiles.OpenProtected(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles));
            string path = Path.Combine(files.Root, "OpenBlade.LocalDevEnrollment.lock");
            if (ManagedMailboxRecovery.ReadOptional(files, path) is null)
            { files.PublishCustody(path, NativeCanonical.Lines("OpenBlade.FirstEnrollmentMutex.v2")); }
            return new CombinedLease(new EnrollmentLease(files, files.AcquireServiceCustody(path)), native);
        }
        catch { files?.Dispose(); native.Dispose(); throw; }
    }

    internal static IDisposable AcquireManagedEnrollmentChangeCustody(WindowsNativeEpochFiles files, ManagedMailboxNativeCustody? native = null)
    {
        FileStream? exclusion = null;
        try
        {
            exclusion = files.AcquireServiceCustody(Path.Combine(files.Root, "exclusion.lock"));
            if (native is not null) { ManagedMailboxRecovery.Resolve(files, native); }
            else
            {
                var selected = ManagedMailboxRecovery.Selected(files);
                if (selected is not null) { ManagedMailboxRecovery.ValidateTerminal(files, selected); }
            }
            return new EnrollmentLease(files, exclusion);
        }
        catch (Exception error)
        {
            exclusion?.Dispose(); files.Dispose();
            throw new IOException("Stop the managed Service and resolve mailbox transfer custody before enrollment maintenance; no maintenance changes were admitted.", error);
        }
    }
    private sealed class EnrollmentLease(IDisposable files, IDisposable exclusion) : IDisposable
    { public void Dispose() { try { exclusion.Dispose(); } finally { files.Dispose(); } } }

    // Called before any enrollment replacement/removal. This deliberately does
    // not invent a drain certificate from metadata retirement or SCM STOPPED.
    // An active native selection must first complete its coordinated stop path.
    [System.Runtime.Versioning.SupportedOSPlatform("windows")]
    public static void RequireReadyForEnrollmentChange()
    {
        if (CurrentMaintenance.Value is { } retained)
        {
            // The same original locks remain held through both maintenance
            // checks and all byte mutations; do not reacquire our own mutexes.
            retained.RequireSafe();
            return;
        }
        using var native = ManagedMailboxNativeCustody.Acquire(LocalDevNativePackageTrust.Default);
        native.RequireSafe();
    }
}
