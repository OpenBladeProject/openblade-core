using OpenBlade.NativeCustody;
using OpenBlade.NativePackages;

namespace OpenBlade.Deployment;

// Only the protected enrollment adapter may choose a LocalDev key. This type is
// internal; no public API accepts a caller public key as installed trust.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed class NativeLocalDevEnrollment : IDisposable
{
    private readonly WindowsNativeEpochFiles? storage;
    private readonly FileStream? held;
    internal Guid InstallationId { get; }
    internal OpenBladeReleaseTrustPolicy Policy { get; }
    internal byte[] Projection { get; private init; } = [];
    private NativeLocalDevEnrollment(Guid installation, OpenBladeReleaseTrustPolicy policy,
        WindowsNativeEpochFiles? storage, FileStream? held)
    { InstallationId = installation; Policy = policy; this.storage = storage; this.held = held; }

    internal static NativeLocalDevEnrollment Acquire()
    {
        string root = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData),
            "OpenBlade", "LocalDevDeploymentBroker");
        var storage = WindowsNativeEpochFiles.OpenProtected(root);
        FileStream? held = null;
        try
        {
            held = storage.OpenFile(Path.Combine(root, "enrollment.json"));
            return FromCanonical(WindowsNativeEpochFiles.ReadBounded(held, 2048), storage, held);
        }
        catch { held?.Dispose(); storage.Dispose(); throw; }
    }

    internal static NativeLocalDevEnrollment FromProtectedProjection(byte[] bytes)
    {
        var projection = NativeVerificationProjection.Parse(bytes);
        return new(projection.Installation, new(true, [new(projection.Key, projection.Spki)]), null, null) { Projection = (byte[])bytes.Clone() };
    }

    internal static NativeLocalDevEnrollment FromHeld(FileStream original)
    {
        original.Position = 0;
        return FromCanonical(WindowsNativeEpochFiles.ReadBounded(original, 2048), null, null);
    }
    // Strict: a malformed enrollment refuses as invalid data, like any other
    // custody record, so admission fences instead of failing unclassified.
    private static NativeLocalDevEnrollment FromCanonical(byte[] bytes, WindowsNativeEpochFiles? storage, FileStream? held)
    {
        try { return FromCanonicalCore(bytes, storage, held); }
        catch (Exception error) when (error is System.Text.Json.JsonException or InvalidOperationException or KeyNotFoundException or FormatException)
        { throw new InvalidDataException("Native LocalDev enrollment is malformed.", error); }
    }
    private static NativeLocalDevEnrollment FromCanonicalCore(byte[] bytes, WindowsNativeEpochFiles? storage, FileStream? held)
    {
        using var document = System.Text.Json.JsonDocument.Parse(bytes);
        string[] required = ["schemaVersion", "installationId", "enrolledAccountSid", "deploymentPolicyId", "brokerVersion",
                "developmentSigningKeyId", "developmentSigningSubjectPublicKeyInfoBase64", "enrolledAt"];
        var names = new HashSet<string>(StringComparer.Ordinal);
        foreach (var property in document.RootElement.EnumerateObject())
        {
            if (!names.Add(property.Name) || !required.Contains(property.Name, StringComparer.Ordinal)
                && property.Name != "cpuVoltageValidationEnabled")
            { throw new InvalidDataException("Native trust enrollment schema differs."); }
        }
        var enrollment = document.RootElement;
        if (required.Any(name => !names.Contains(name)) || enrollment.GetProperty("schemaVersion").GetInt32() != 1
            || !Guid.TryParseExact(enrollment.GetProperty("installationId").GetString(), "D", out var installation)
            || installation == Guid.Empty || installation == Guid.Parse(NativeReleaseTrust.Installation))
        { throw new InvalidDataException("Native LocalDev enrollment is unavailable."); }
        string key = enrollment.GetProperty("developmentSigningKeyId").GetString() ?? throw new InvalidDataException();
        string spki = enrollment.GetProperty("developmentSigningSubjectPublicKeyInfoBase64").GetString() ?? throw new InvalidDataException();
        return new(installation, new(true, [new(key, spki)]), storage, held)
        {
            Projection = NativeCanonical.Lines("OpenBlade.NativeVerification.v1", "LocalDev", installation.ToString("D"),
                enrollment.GetProperty("deploymentPolicyId").GetString() ?? throw new InvalidDataException(), key, spki, NativeCanonical.Digest(bytes))
        };
    }

#if OPENBLADE_NATIVE_PACKAGE_TESTS
    // Algorithm-only/private-filesystem test seam. It does not exist in product builds.
    internal static NativeLocalDevEnrollment ForAlgorithmTests(Guid installation, OpenBladeReleaseTrustPolicy policy)
        => new(installation, policy, null, null)
        {
            Projection = NativeCanonical.Lines("OpenBlade.NativeVerification.v1", "LocalDev", installation.ToString("D"),
                "offline-policy", policy.TrustedKeys.Single().KeyId, policy.TrustedKeys.Single().SubjectPublicKeyInfoBase64, new string('a', 64))
        };
#endif
    public void Dispose() { held?.Dispose(); storage?.Dispose(); }
}
