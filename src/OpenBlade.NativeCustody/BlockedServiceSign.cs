using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using System.Security.AccessControl;
using System.Security.Principal;
using Microsoft.Win32.SafeHandles;

namespace OpenBlade.NativeCustody;

// How a managed Service that runs without having taken over the laptop tells
// that to Setup. Setup cannot ask its pipe: the two are often of different
// versions, and the pipe answers only its own protocol number. This name and what
// it means must therefore never change.
//
// It is an event that nobody signals or waits for. Its name has the process ID,
// and it ends with the process. Any user can create an event of that name, so only
// one that LocalSystem owns counts. An ordinary user can take the name first, and
// Setup then does not recognize the Service. Its log says so.
[SupportedOSPlatform("windows")]
internal static class BlockedServiceSign
{
    private const uint ReadControl = 0x20000, ManualReset = 1;
    private const int FileNotFound = 2;
    private static SecurityIdentifier LocalSystem { get; } = new(WellKnownSidType.LocalSystemSid, null);

    internal static string Name(int processId) => FormattableString.Invariant($"Global\\OpenBlade.Service.Blocked.{processId}");

    // Shown until it is disposed. Null when it could not be shown, with the reason.
    internal static IDisposable? Show(out string? failure) => Show(Environment.ProcessId, LocalSystem, out failure);

    internal static IDisposable? Show(int processId, SecurityIdentifier owner, out string? failure)
    {
        // LocalSystem would by default create it for the administrators. They may
        // only read who owns it.
        SafeWaitHandle sign = Create(Name(processId), new RawSecurityDescriptor($"O:{owner.Value}D:P(A;;GA;;;{owner.Value})(A;;RC;;;BA)"), out int error);
        if (error == 0) { failure = null; return sign; }
        sign.Dispose();
        failure = FormattableString.Invariant($"Win32 error {error}: {new Win32Exception(error).Message}");
        return null;
    }

    // One that exists is not this process's own and proves nothing: it is an error.
    internal static SafeWaitHandle Create(string name, RawSecurityDescriptor security, out int error)
    {
        byte[] descriptor = new byte[security.BinaryLength];
        security.GetBinaryForm(descriptor, 0);
        GCHandle pinned = GCHandle.Alloc(descriptor, GCHandleType.Pinned);
        try
        {
            var attributes = new SecurityAttributes { Length = Marshal.SizeOf<SecurityAttributes>(), Descriptor = pinned.AddrOfPinnedObject() };
            SafeWaitHandle created = CreateEventExW(ref attributes, name, ManualReset, ReadControl);
            error = Marshal.GetLastPInvokeError();
            return created;
        }
        finally { pinned.Free(); }
    }

    internal static bool IsShownBy(int processId) => IsShownBy(processId, LocalSystem);

    internal static bool IsShownBy(int processId, SecurityIdentifier owner)
    {
        using SafeWaitHandle sign = OpenEventW(ReadControl, false, Name(processId));
        int error = Marshal.GetLastPInvokeError();
        if (sign.IsInvalid && error == FileNotFound) { return false; }
        SecurityIdentifier? found = sign.IsInvalid ? null : Describe(sign, AccessControlSections.Owner).Owner;
        if (found == owner) { return true; }
        Trace.TraceWarning("Another program holds the name {0} (owner {1}, Win32 error {2}), so Setup cannot tell whether the OpenBlade service is blocked.",
            Name(processId), found?.Value ?? "unknown", error);
        return false;
    }

    internal static RawSecurityDescriptor Describe(SafeWaitHandle sign, AccessControlSections sections) =>
        new(new Security(sign, sections).GetSecurityDescriptorBinaryForm(), 0);

    private sealed class Security(SafeWaitHandle handle, AccessControlSections sections) : NativeObjectSecurity(false, ResourceType.KernelObject, handle, sections)
    {
        public override Type AccessRightType => typeof(int);
        public override Type AccessRuleType => typeof(AccessRule);
        public override Type AuditRuleType => typeof(AuditRule);
        public override AccessRule AccessRuleFactory(IdentityReference identityReference, int accessMask, bool isInherited, InheritanceFlags inheritanceFlags,
            PropagationFlags propagationFlags, AccessControlType type) => throw new NotSupportedException();
        public override AuditRule AuditRuleFactory(IdentityReference identityReference, int accessMask, bool isInherited, InheritanceFlags inheritanceFlags,
            PropagationFlags propagationFlags, AuditFlags flags) => throw new NotSupportedException();
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct SecurityAttributes { internal int Length; internal nint Descriptor; internal int Inherit; }
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true, ExactSpelling = true)]
    private static extern SafeWaitHandle CreateEventExW(ref SecurityAttributes attributes, string name, uint flags, uint access);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true, ExactSpelling = true)]
    private static extern SafeWaitHandle OpenEventW(uint access, [MarshalAs(UnmanagedType.Bool)] bool inherit, string name);
}
