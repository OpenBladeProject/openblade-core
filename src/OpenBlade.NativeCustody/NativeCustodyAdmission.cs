using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.Runtime.Versioning;

namespace OpenBlade.NativeCustody;

// Custody admission refused: retained history needs a trust domain this build
// does not have, or custody evidence is structurally unresolved. A retry reads
// the same evidence, so the caller must not take control and should not retry.
internal sealed class NativeCustodyFenceException(Exception cause) : Exception(cause.Message, cause);

// A custody file was in use, or the disk was too slow, for the whole retry
// bound. That says nothing about custody itself, so it is never a fence:
// startup fails and the caller may be restarted.
internal sealed class NativeCustodyContentionException(Exception last)
    : Exception("Native custody was not available in time, because a program is using its files or the disk is slow; startup did not take control and can be retried. Detail: "
        + NativeCustodyAdmission.Detail(last), last);

internal static class NativeCustodyAdmission
{
    internal enum Failure { Contention, Fence, Unclassified }

    // The Win32 errors admission retries. WindowsNativeEpochFiles checks a held
    // entry's trust on exactly these before they can reach this classifier.
    // OplockBreakInProgress is its own report of an open that started an
    // oplock break it will not wait for (#1028).
    // DeletePending is only the native store's own report: it was deleted and is
    // gone once its last handle closes.
    internal const int SharingViolation = 32, LockViolation = 33, DeletePending = 303, OplockBreakInProgress = 742;
    private const int FileNotFound = 2, PathNotFound = 3;
    private const int SharingViolationHResult = unchecked((int)0x80070020), LockViolationHResult = unchecked((int)0x80070021);

    // Six attempts over about six seconds: long enough for a stopping Service
    // to release its custody, short enough that startup soon fails and SCM's
    // restart backoff takes over.
    internal static IReadOnlyList<TimeSpan> ContentionWaits { get; } =
        [TimeSpan.FromMilliseconds(250), TimeSpan.FromMilliseconds(500), TimeSpan.FromSeconds(1), TimeSpan.FromSeconds(2), TimeSpan.FromSeconds(2)];

    // Exactly these fence: the refusing authenticator's refusal, the trust
    // domain's own authentication failure, IOException (NativeRecoveryException
    // among them), InvalidDataException (including a malformed record field,
    // see NativeCanonical.Base64, or LocalDev enrollment) and
    // UnauthorizedAccessException. Anything else is unclassified and fails
    // startup without a fence.
    [SupportedOSPlatform("windows")]
    internal static Failure Classify(Exception error, INativePackageAuthenticator trust)
    {
        if (IsContention(error)) { return Failure.Contention; }
        return error is NativePackageTrustRefusedException or IOException or InvalidDataException or UnauthorizedAccessException
            || trust.IsAuthenticationFailure(error) ? Failure.Fence : Failure.Unclassified;
    }

    // Sharing (32) and lock (33) violations, a native store that is being
    // deleted (303) and an unawaited oplock break (742) at any depth, including
    // the raw custody open's Win32 error inside a NativeRecoveryException.
    // Access denied (5) is fenced, not retried: these custody files are opened
    // existing and never deleted, and records are replaced only under the
    // writer lock, so a delete-pending open of one is not expected here and
    // cannot be told apart from a DACL or ownership refusal. Optional storage and
    // enrollment filters use this same predicate, so contention they meet
    // reaches Admit instead of being adopted as absent storage.
    internal static bool IsContention(Exception error)
    {
        for (Exception? current = error; current is not null; current = current.InnerException)
        {
            if (current is Win32Exception { NativeErrorCode: SharingViolation or LockViolation or DeletePending or OplockBreakInProgress }) { return true; }
            if (current is IOException && current.HResult is SharingViolationHResult or LockViolationHResult) { return true; }
        }
        return false;
    }

    // Windows did not let this process read the records, or their folders do not
    // have the permissions that they need. The refusal then says nothing about
    // the records themselves, and it can end with a restart. Runtime I/O errors
    // carry a Win32 code as HRESULT; custody's own have none. A missing entry
    // was read as missing, so it is about the records, and alone it is no access
    // failure at any depth. Another failure in the chain still is one.
    internal static bool IsAccessFailure(Exception error)
    {
        for (Exception? current = error; current is not null; current = current.InnerException)
        {
            int? code = current switch
            {
                Win32Exception win32 => win32.NativeErrorCode,
                IOException when current.HResult >>> 16 == 0x8007 => current.HResult & 0xFFFF,
                _ => null,
            };
            if (current is UnauthorizedAccessException || code is not (null or FileNotFound or PathNotFound)) { return true; }
        }
        return false;
    }

    // The chain's distinct messages, outermost first, plus its first Win32
    // error code, so a wrapped open keeps the path it could not retain. The
    // Win32 system text says no more than its code.
    internal static string Detail(Exception error)
    {
        var messages = new List<string>();
        int? code = null;
        for (Exception? current = error; current is not null; current = current.InnerException)
        {
            if (current is Win32Exception win32) { code ??= win32.NativeErrorCode; }
            else if (!messages.Contains(current.Message, StringComparer.Ordinal)) { messages.Add(current.Message); }
        }
        string detail = messages.Count == 0 ? error.Message : string.Join(" Caused by: ", messages);
        return code is { } value ? detail + " (Win32 error " + value.ToString(CultureInfo.InvariantCulture) + ")" : detail;
    }

    // Retries only contention, logging each wait. Each attempt is a complete
    // fresh admission, the same one a restarted process runs, so it re-reads
    // custody state and still fences on real evidence. The trust is the one
    // the admission authenticates with.
    [SupportedOSPlatform("windows")]
    internal static T Admit<T>(Func<T> admit, INativePackageAuthenticator trust, Action<TimeSpan>? wait = null)
    {
        wait ??= Thread.Sleep;
        for (int attempt = 0; ; attempt++)
        {
            try { return admit(); }
            catch (Exception error)
            {
                switch (Classify(error, trust))
                {
                    case Failure.Contention when attempt < ContentionWaits.Count:
                        Trace.TraceWarning("Native custody is not available, because a program is using its files or the disk is slow; admission retries in {0} ms: {1}",
                            ContentionWaits[attempt].TotalMilliseconds.ToString(CultureInfo.InvariantCulture), Detail(error));
                        break;
                    case Failure.Contention: throw new NativeCustodyContentionException(error);
                    case Failure.Fence: throw new NativeCustodyFenceException(error);
                    default: throw;
                }
            }
            wait(ContentionWaits[attempt]);
        }
    }
}
