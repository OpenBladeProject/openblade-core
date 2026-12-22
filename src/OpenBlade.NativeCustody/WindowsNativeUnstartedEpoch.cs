using System.Runtime.Versioning;

namespace OpenBlade.NativeCustody;

// Closes the epoch of a Setup run that failed before any native code could
// start, so that the managed Service Setup restores is admitted again. Custody
// still accepts only what it always did: a retired generation, or a
// preparation its managed transfer cancels.
[SupportedOSPlatform("windows")]
internal static class WindowsNativeUnstartedEpoch
{
    // The caller has disposed its transaction, so this takes the writer itself
    // and decides everything from the files. A failure leaves the fence.
    internal static async Task RetireAsync(WindowsNativeEpochFiles files, IAuthenticatedNativePackage package, Guid request,
        NativeEpochReservation reservation, WindowsManagedMailboxTransfer? managedTransfer, CancellationToken token)
    {
        if (reservation.Epoch is not { } epoch
            || !WindowsNativeEpochTransaction.FinishPreparation(files, package, request, reservation, managedTransfer)) { return; }
        var view = files.RetainView();
#if OPENBLADE_NATIVE_PACKAGE_TESTS
        view.PublishedForTests = files.PublishedForTests;
#endif
        WindowsNativeInstalledSelection? selection = null;
        try
        {
            // This also finishes a publication that stopped between its records.
            selection = await WindowsNativeInstalledSelection.OpenForSetupAsync(package.Authenticator, view, token);
            if (selection is null || selection.Record.Epoch != epoch || selection.Record.Request != request.ToString("N"))
            { throw new NativeRecoveryException(NativeRecoveryReason.UnknownAttemptHistory, "The selected native epoch is not the one this Setup run prepared."); }
            selection.RetireNeverStarted();
        }
        finally { selection?.Dispose(); view.Dispose(); }
    }
}
