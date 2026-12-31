using Microsoft.Extensions.Logging;
using OpenBlade.NativeCustody;
using OpenBlade.Protocol;

namespace OpenBlade.Service;

// Owns exclusion before production factory construction and through late work.
// Construction does no machine I/O: Open acquires custody, and until then the
// transport lifetime refuses every mailbox reservation.
internal sealed class ServiceMailboxHandoff : IDisposable
{
    private IManagedMailboxRun? run;
    private ManagedMailboxStartup.Admission? startup;
    private int openAttempted;
    private int quarantined;
    private int completionAttempted;
    private Task? ownerRetirement;
    private Func<Task>? retainedOwnerClose;
    private Action? retainedGuardianProof;
    internal MailboxLifetime Lifetime { get; } = new();
    // Fresh native custody computed this handback binding at this start; the
    // Service adopts only a record bound to it. Without an admission there is
    // no evidence of "no handback", so this refuses instead of reading empty.
    internal NativeHandbackBinding NativeHandbacks =>
        startup?.NativeHandbacks ?? throw new InvalidOperationException("Native custody admission is not open.");
    private readonly Func<ManagedMailboxStartup.Admission> admit = OpenProductAdmission;
    private readonly Action<TimeSpan>? contentionWait;
    private readonly INativePackageAuthenticator trust = ProductTrust;
    public ServiceMailboxHandoff()
    {
        Lifetime = new(admitted: false);
    }
    // Tests inject the admission that the hosted startup's Open acquires, may
    // replace the contention retry's sleep, and name the trust that admission
    // authenticates with.
    internal ServiceMailboxHandoff(Func<ManagedMailboxStartup.Admission> admit, Action<TimeSpan>? contentionWait = null,
        INativePackageAuthenticator? trust = null) : this()
    { this.admit = admit; this.contentionWait = contentionWait; this.trust = trust ?? ProductTrust; }

    // Called once by ServiceMailboxCustodyStartup, which the host constructs before Worker.
    // NativeCustody retries lock contention and classifies every other failure;
    // only its fence stops the host, and contention that outlasts the retry
    // fails startup so SCM restarts the Service.
    internal void Open()
    {
        if (Interlocked.Exchange(ref openAttempted, 1) != 0)
        { throw new IOException("Service mailbox custody is never reacquired."); }
        try { startup = NativeCustodyAdmission.Admit(admit, trust, contentionWait); }
        catch (NativeCustodyFenceException fence) { throw new ServiceCustodyFencedException(fence.InnerException!); }
        run = startup.Run;
        Lifetime.Admit();
    }

#if OPENBLADE_LOCAL_DEV_DEPLOYMENT
    // LocalDev authenticates native and mailbox history with its enrollment,
    // and its broker may supply an enrolled image's managed handoff upgrade.
    private static INativePackageAuthenticator ProductTrust => OpenBlade.Deployment.LocalDevNativePackageTrust.Default;
    private static ManagedMailboxStartup.Admission OpenProductAdmission() =>
        OpenProductAdmission(ProductTrust, native =>
        {
            if (!WindowsManagedMailboxRun.IsEnrolledImage) { return null; }
            using var upgrade = OpenBlade.DeploymentBroker.BrokerNativePackageCommitmentProducer
                .OpenManagedCurrentAsync(CancellationToken.None).GetAwaiter().GetResult();
            return WindowsManagedMailboxRun.Start(upgrade, native);
        });
#else
    // Other builds have the Release trust domain and no broker. Setup keeps the
    // signed package that it installed this Service from, and the Service
    // enrolls with that. Without a release key there is no trust domain and
    // nothing enrolls. A Service that does not enroll runs all the same: the
    // unenrolled exclusion still resolves every retained epoch, transfer and
    // legacy history, which refuses and fences startup when it needs trust.
    private static INativePackageAuthenticator ProductTrust { get; } = OpenBlade.NativePackages.ReleaseNativePackageTrust.Product;
    private static ManagedMailboxStartup.Admission OpenProductAdmission() =>
        OpenProductAdmission(ProductTrust, native => EnrollsWith(native.PackageTrust) && WindowsManagedMailboxRun.IsEnrolledImage
            ? WindowsManagedMailboxRun.Start(incoming: null, native) : null);
    internal static bool EnrollsWith(INativePackageAuthenticator trust) => trust is OpenBlade.NativePackages.ReleaseNativePackageTrust;
#endif

    private static ManagedMailboxStartup.Admission OpenProductAdmission(INativePackageAuthenticator trust,
        Func<ManagedMailboxNativeCustody, IManagedMailboxRun?> enroll) =>
        ManagedMailboxStartup.Open(() => ManagedMailboxNativeCustody.AcquireForService(trust),
            WindowsManagedMailboxRun.AcquireLegacyExclusion, enroll, WindowsManagedMailboxRun.AcquireUnenrolledExclusion);
    internal ServiceMailboxHandoff(IManagedMailboxRun run) { this.run = run; }
    // An admission produced by ManagedMailboxStartup.Open over injected storage.
    internal ServiceMailboxHandoff(ManagedMailboxStartup.Admission startup) { this.startup = startup; run = startup.Run; }

    internal Task CompleteAsync(IVerifiedBladeDeviceProvider provider, IServiceControlRuntime runtime, bool intentionalStop, CancellationToken token)
    {
        if (provider is not WindowsVerifiedBladeDeviceProvider tracked || runtime is not ServiceControlRuntime actual)
        { throw new IOException("Service runtime has no tracked mailbox/guardian custody proof."); }
        if (!ReferenceEquals(tracked.MailboxLifetime, Lifetime))
        { throw new IOException("Service provider belongs to another transport lifetime scope."); }
        return CompleteCoreAsync(
            tracked.RetireMailboxOwnersAsync,
            () => { actual.RequireMailboxGuardianQuiescent(); tracked.RequireTransportDelegationClear(); },
            intentionalStop, token);
    }

    // Injected resource tests use this same aggregate; production callbacks above
    // are bound to the actual provider and complete guardian ownership contract.
    internal async Task CompleteCoreAsync(Func<Task> closeOwners, Action requireGuardianClear, bool intentionalStop, CancellationToken token)
    {
        if (Interlocked.Exchange(ref completionAttempted, 1) != 0)
        { throw new IOException("Service transport retirement is never replayed."); }
        retainedOwnerClose = closeOwners;
        retainedGuardianProof = requireGuardianClear;
        try
        {
            token.ThrowIfCancellationRequested();
            retainedGuardianProof!();
            // Worker producers and guarded lifecycle cleanup have already stopped.
            // The remaining owner close may need its own admitted getter/cleanup.
            // Run synchronous Dispose off the caller so its remaining budget also
            // bounds that phase; retain the actual task through timeout or fault.
            ownerRetirement = Task.Run(async () =>
            {
                try { await retainedOwnerClose!().ConfigureAwait(false); }
                catch (Exception error) { Lifetime.Fail(error); throw; }
                finally { Lifetime.Seal(); }
            }, CancellationToken.None);
            await ownerRetirement.WaitAsync(token).ConfigureAwait(false);
            await Lifetime.WhenTerminal.WaitAsync(token).ConfigureAwait(false);
            retainedGuardianProof!();
            token.ThrowIfCancellationRequested();
            if (!Lifetime.SuccessfullyTerminal) { throw new IOException("Service transport retirement is unresolved."); }
            if (intentionalStop) { run?.PublishQuiescent(); }
        }
        catch (Exception error)
        {
            Lifetime.Fail(error);
            if (ownerRetirement is null) { Lifetime.Seal(); }
            throw;
        }
    }

    public void Dispose()
    {
        if (ownerRetirement?.IsCompletedSuccessfully != true || !Lifetime.SuccessfullyTerminal)
        {
            // Keep process-wide custody on timeout/fault, even when DI teardown
            // drops the provider. OS process exit cannot mint a receipt.
            if (Interlocked.Exchange(ref quarantined, 1) == 0)
            { _ = System.Runtime.InteropServices.GCHandle.Alloc(this); }
            return;
        }
        if (startup is not null) { startup.Dispose(); } else { run?.Dispose(); }
        retainedOwnerClose = null;
        retainedGuardianProof = null;
    }
}

// The host constructs hosted services in registration order after its lifetime
// starts, so registering this before Worker acquires custody before Worker's
// dependencies construct the production factories, at the same point in startup
// where DI resolution of the handoff used to acquire it.
internal sealed class ServiceMailboxCustodyStartup : IHostedService
{
    public ServiceMailboxCustodyStartup(ServiceMailboxHandoff handoff, ILogger<ServiceMailboxCustodyStartup> logger)
    {
        // Contention that outlasts the retry fails startup for SCM to restart;
        // log why, so a custody held for a long time leaves a durable reason.
        try { handoff.Open(); }
        catch (NativeCustodyContentionException error)
        {
            logger.LogCritical(error, "{NativeCustodyContention}", error.Message);
            throw;
        }
    }
    public Task StartAsync(CancellationToken cancellationToken) => Task.CompletedTask;
    public Task StopAsync(CancellationToken cancellationToken) => Task.CompletedTask;
}
