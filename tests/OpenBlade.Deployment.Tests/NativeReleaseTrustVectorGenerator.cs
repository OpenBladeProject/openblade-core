using System.Security.Cryptography;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.Json.Serialization;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;
using static OpenBlade.Testing.NativeReleaseTrustVectors;

namespace OpenBlade.Deployment.Tests;

// Makes native-release-trust-v1.json. Every run makes new throwaway keys and
// forgets their private halves, so a new case remakes the whole file:
//   set OPENBLADE_REGENERATE_NATIVE_RELEASE_TRUST to the path of the file in
//   tools/openblade-windows-host/tests/data and run NativeReleaseTrustTests.
// These are test vectors. Real release signing never uses this class.
internal sealed class NativeReleaseTrustVectorGenerator : IDisposable
{
    private const string Product = NativeReleaseTrust.Installation;
    private const string Computer = "11111111-1111-1111-1111-111111111111";
    private const string LocalDev = "LocalDev", Release = "Release";
    private static readonly byte[] Installer = "OpenBlade test installer, not a program"u8.ToArray();
    private static readonly JsonSerializerOptions Json = new(JsonSerializerOptions.Web)
    { Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping, DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull };

    private readonly Dictionary<string, ECDsa> keys = new[] { "signing", "spare", "other", "localDev" }
        .ToDictionary(name => name, _ => ECDsa.Create(ECCurve.NamedCurves.nistP256));
    private readonly List<PackageCase> cases = [];

    public void Dispose() { foreach (var key in keys.Values) { key.Dispose(); } }

    internal static string Generate()
    {
        using var generator = new NativeReleaseTrustVectorGenerator();
        return generator.Write();
    }

    private string Write()
    {
        VersionCase[] versions = [.. Versions()];
        Domains();
        Installations();
        foreach (var item in versions)
        {
            Add($"{item.Domain} version {JsonSerializer.Serialize(item.Version, Json)}", item.Domain,
                Manifest(item.Domain, KeyOf(item.Domain), ("version", item.Version)), item.Words is null ? "ManifestInvalid" : null);
        }
        Texts(Release, "release");
        Texts(LocalDev, LocalDev);
        Records();
        Assert.Equal(cases.Count, cases.Select(item => item.Name).Distinct(StringComparer.Ordinal).Count());

        byte[] changed = [.. Installer];
        changed[0] ^= 1;
        InstallerCase[] installers =
        [
            new("signed", null, Installer),
            new("changed", "InstallerHashMismatch", changed),
            new("shorter", "InstallerSizeMismatch", Installer[1..]),
            new("longer", "InstallerSizeMismatch", [.. Installer, 0]),
            new("empty", "InstallerSizeMismatch", []),
        ];
        var publicKeys = keys.Keys.ToDictionary(name => name, Spki);
        publicKeys["malformed"] = "not base64";
        publicKeys["spaced"] = Spki("spare") + " ";
        string[] members =
        [
            "\"note\": " + Text("The LocalDev and Release trust domains, replayed by the managed and native readers. "
                + "NativeReleaseTrustVectorGenerator makes it with throwaway keys; no build may trust them. "
                + "releaseKeys names the keys a case treats as built in and recordsOnly those of them that sign nothing new, reason is the managed refusal and nativeReason the native one."),
            "\"builtInKeys\": []",
            "\"builtInRecordsOnlyKeys\": []",
            "\"installation\": " + Text(Product),
            "\"keys\": " + Text(publicKeys),
            "\"versions\": " + Rows(versions),
            "\"installers\": " + Rows(installers),
            "\"cases\": " + Rows([.. cases]),
        ];
        return "{\n  " + string.Join(",\n  ", members) + "\n}\n";
    }

    private static string Text<T>(T value) => JsonSerializer.Serialize(value, Json);
    private static string Rows<T>(T[] rows) => "[\n    " + string.Join(",\n    ", rows.Select(Text)) + "\n  ]";

    private static string KeyOf(string domain) => domain == Release ? "signing" : "localDev";
    private string Spki(string key) => Convert.ToBase64String(keys[key].ExportSubjectPublicKeyInfo());
    private string Id(string key) => NativeCanonical.Digest(keys[key].ExportSubjectPublicKeyInfo());

    // The prefixes are written out, so the vectors also pin the product's own.
    private byte[] Sign(string key, string domain, string manifest) => keys[key].SignData(Encoding.UTF8.GetBytes(domain switch
    {
        Release => "OpenBlade-Release-Deployment-Manifest-v1\0",
        LocalDev => "OpenBlade-Local-Dev-Deployment-Manifest-v1\0",
        _ => "",
    } + manifest), HashAlgorithmName.SHA256);

    private string Manifest(string domain, string key, params (string Name, JsonNode Value)[] changes)
    {
        var manifest = new JsonObject
        {
            ["schemaVersion"] = 1,
            ["signatureAlgorithm"] = "ECDSA-P256-SHA256-P1363",
            ["signingKeyCurve"] = "P-256",
            ["signingKeyId"] = Id(key),
            ["installationId"] = domain == Release ? Product : Computer,
            ["sequence"] = 1,
            ["channel"] = domain,
            ["product"] = "OpenBlade",
            ["version"] = domain == Release ? "1.2.3" : "65535.1.2.3",
            ["sourceRevision"] = new string('a', 40),
            ["architecture"] = "x64",
            ["minimumWindowsBuild"] = 26100,
            ["installerFileName"] = "OpenBlade-Setup.exe",
            ["bundleId"] = "OSSBlade.OpenBlade",
            ["providerKey"] = "OSSBlade.OpenBlade",
            ["upgradeCode"] = "FF859CA9-D69F-4995-A2AD-69E540E45724",
            ["installerSize"] = Installer.Length,
            ["installerSha256"] = NativeCanonical.Digest(Installer),
        };
        foreach (var (name, value) in changes) { manifest[name] = value; }
        return manifest.ToJsonString(Json);
    }

    private string ReleaseRecord(string key, params (int Field, string Value)[] changes) =>
        Record([Release, Product, "built-in-release-keys", Id(key), Spki(key), new string('0', 64)], changes);
    private string LocalDevRecord(string key = "localDev", params (int Field, string Value)[] changes) =>
        Record([LocalDev, Computer, "test-vector-only", Id(key), Spki(key), new string('b', 64)], changes);
    private static string Record(string[] fields, (int Field, string Value)[] changes)
    {
        foreach (var (field, value) in changes) { fields[field] = value; }
        return "OpenBlade.NativeVerification.v1\n" + string.Join('\n', fields) + "\n";
    }

    // A package signed by the usual key of its domain, or with the signature given.
    private void Add(string name, string domain, string manifest, string? reason, byte[]? signature = null, string? native = null) =>
        Add(name, reason is null ? domain : null, reason, domain == Release ? ReleaseRecord("signing") : LocalDevRecord(),
            manifest, signature ?? Sign(KeyOf(domain), domain, manifest), native);

    private void Add(string name, string? accepts, string? reason, string record, string manifest, byte[] signature,
        string? native = null, string[]? builtIn = null, string[]? recordsOnly = null) =>
        cases.Add(new(name, accepts, reason, native ?? reason switch
        {
            null => null,
            "Projection" => "Record",
            "Installation" => "Installation",
            "UnknownSigningKey" => "Key",
            "SignatureInvalid" or "SignatureLengthInvalid" => "Signature",
            _ => "Manifest",
        }, builtIn ?? ["signing", "spare"], recordsOnly, record, manifest, signature));

    private void Domains()
    {
        string release = Manifest(Release, "signing"), localDev = Manifest(LocalDev, "localDev");
        byte[] releaseSignature = Sign("signing", Release, release), localDevSignature = Sign("localDev", LocalDev, localDev);
        Add("release, right key", Release, release, null);
        Add("release, nightly", Release, Manifest(Release, "signing", ("version", "1.2.3-nightly.4")), null);
        Add("LocalDev", LocalDev, localDev, null);

        string spare = Manifest(Release, "spare"), other = Manifest(Release, "other");
        Add("release, spare key", Release, null, ReleaseRecord("spare"), spare, Sign("spare", Release, spare));
        Add("release, spare key named by the record of the other key", Release, spare, "UnknownSigningKey", Sign("spare", Release, spare));
        Add("release that names the spare key but is signed by the record's key", Release, spare, "UnknownSigningKey", Sign("signing", Release, spare));
        Add("release, key that is not built in", null, "Projection", ReleaseRecord("other"), other, Sign("other", Release, other));
        Add("release, unknown key behind a built-in key's record", Release, other, "UnknownSigningKey", Sign("other", Release, other));
        Add("release, signature of another key", Release, release, "SignatureInvalid", Sign("other", Release, release));
        Add("LocalDev that names another key than its record", LocalDev, Manifest(LocalDev, "other"), "UnknownSigningKey");

        // A key for records only still opens what the computer already holds.
        Add("release, its key for records only", Release, null, ReleaseRecord("signing"), release, releaseSignature, recordsOnly: ["signing"]);
        Add("release, spare key for records only", Release, null, ReleaseRecord("spare"), spare, Sign("spare", Release, spare), recordsOnly: ["spare"]);
        Add("release, right key beside a spare for records only", Release, null, ReleaseRecord("signing"), release, releaseSignature, recordsOnly: ["spare"]);
        Add("release, changed after its key was for records only", null, "SignatureInvalid", ReleaseRecord("signing"), release,
            Sign("other", Release, release), recordsOnly: ["signing"]);

        foreach (var (name, builtIn) in new (string, string[])[]
        {
            ("no built-in release key", []),
            ("its key built in twice", ["signing", "signing"]),
            ("a malformed key built in beside it", ["signing", "malformed"]),
            ("white space in the key built in beside it", ["signing", "spaced"]),
        })
        {
            Add("release, " + name, null, "Projection", ReleaseRecord("signing"), release, releaseSignature, builtIn: builtIn);
            Add("LocalDev, " + name.Replace("its key", "a release key", StringComparison.Ordinal).Replace("beside it", "for releases", StringComparison.Ordinal),
                LocalDev, null, LocalDevRecord(), localDev, localDevSignature, builtIn: builtIn);
        }

        Add("release signed for LocalDev by the release key", Release, release, "SignatureInvalid", Sign("signing", LocalDev, release));
        Add("release signed without a domain", Release, release, "SignatureInvalid", Sign("signing", "none", release));
        string shared = Manifest(LocalDev, "signing");
        Add("LocalDev manifest signed as a release by the release key", Release, shared, "ManifestInvalid", native: "OtherDomain");
        Add("LocalDev manifest with a valid LocalDev signature in a release record", Release, shared, "ManifestInvalid", Sign("signing", LocalDev, shared), "OtherDomain");
        Add("LocalDev, a key both domains know", LocalDev, null, LocalDevRecord("signing"), shared, Sign("signing", LocalDev, shared));
        Add("LocalDev signed for release by a key both domains know", null, "SignatureInvalid", LocalDevRecord("signing"), shared, Sign("signing", Release, shared));
        Add("release behind an earlier LocalDev record of the same key", null, "ManifestInvalid", LocalDevRecord("signing"), release, releaseSignature, "OtherDomain");
        Add("release behind an earlier LocalDev record of the same key and installation", null, "Projection",
            LocalDevRecord("signing", (1, Product)), release, releaseSignature);
        Add("LocalDev behind an earlier release record", null, "ManifestInvalid", ReleaseRecord("signing"), localDev, localDevSignature, "OtherDomain");
        string relabeled = Manifest(Release, "signing", ("channel", LocalDev));
        Add("release relabeled LocalDev", null, "ManifestInvalid", LocalDevRecord("signing"), relabeled, Sign("signing", LocalDev, relabeled));
        Add("unknown domain in the manifest", Release, Manifest(Release, "signing", ("channel", "Stable")), "ManifestInvalid");
        Add("release with a CPU validation profile", Release, Manifest(Release, "signing", ("schemaVersion", 2),
            ("validationProfile", OpenBladeReleaseManifestCodec.CpuVoltageProfile), ("cpuVoltageManifestSha256", new string('c', 64)),
            ("cpuVoltageServiceVersion", "1.2.3+voltage-validation.aaaaaaaa")), "ManifestInvalid");
    }

    private void Installations()
    {
        const string letters = "abcdefab-cdef-abcd-efab-cdefabcdefab";
        string upper = letters.ToUpperInvariant(), joined = letters.Replace("-", "", StringComparison.Ordinal);
        Add("LocalDev with the product installation", LocalDev, Manifest(LocalDev, "localDev", ("installationId", Product)), "ManifestInvalid");
        Add("LocalDev without dashes in its installation", LocalDev, Manifest(LocalDev, "localDev", ("installationId", joined)), "ManifestInvalid");
        Add("LocalDev with another installation", LocalDev,
            Manifest(LocalDev, "localDev", ("installationId", "22222222-2222-2222-2222-222222222222")), "Installation");
        Add("release with a LocalDev installation", Release, Manifest(Release, "signing", ("installationId", Computer)), "ManifestInvalid");
        Add("release with an upper-case installation", Release,
            Manifest(Release, "signing", ("installationId", Product.ToUpperInvariant())), "ManifestNotCanonical");
        // The record and the manifest agree, so only the shape can refuse them.
        foreach (var (name, record, manifest, accepted) in new[]
        {
            ("LocalDev, installation with letters", letters, letters, true),
            ("LocalDev record with an upper-case installation", upper, letters, false),
            ("LocalDev record and manifest with an upper-case installation", upper, upper, false),
            ("LocalDev record and manifest without dashes in their installation", joined, joined, false),
            ("LocalDev record and manifest with the product installation", Product, Product, false),
            ("LocalDev with an empty installation", Guid.Empty.ToString(), Guid.Empty.ToString(), false),
        })
        {
            string text = Manifest(LocalDev, "localDev", ("installationId", manifest));
            Add(name, accepted ? LocalDev : null, accepted ? null : "Projection", LocalDevRecord("localDev", (1, record)), text, Sign("localDev", LocalDev, text));
        }
    }

    private static IEnumerable<VersionCase> Versions()
    {
        yield return new(Release, "1.2.3", [1, 2, 3, 0]);
        yield return new(Release, "0.0.0", [0, 0, 0, 0]);
        yield return new(Release, "65533.65535.65535", [65533, 65535, 65535, 0]);
        yield return new(Release, "1.2.3-nightly.1", [1, 2, 3, 1]);
        yield return new(Release, "1.2.3-nightly.65535", [1, 2, 3, 65535]);
        foreach (string version in new[]
        {
            "", "1", "1.2", "1.2.3.4", "1.2.3.0", "65535.1.2.3", "65535.1.2", "65534.1.2", "1.65536.3", "1.2.65536",
            "99999999999999999999.1.2", "01.2.3", "1.02.3", "1.2.03", "+1.2.3", "-1.2.3", " 1.2.3", "1.2.3 ", "1.2.3\n", "1..3",
            ".1.2", "1.2.3.", "1,2,3", "v1.2.3", "1.2.3-nightly", "1.2.3-nightly.", "1.2.3-nightly.0", "1.2.3-nightly.01",
            "1.2.3-nightly.65536", "1.2.3-nightly.1.2", "1.2.3-nightly.1\n", "1.2.3-nightly.1-nightly.2", "1.2.3-Nightly.1",
            "1.2.3-nightly1", "1.2-nightly.1", "1.2.3.4-nightly.1", "1.2.3-beta.1", "1.2.3+build", "1.2.3-nightly.1+build", "\u0661.2.3",
        }) { yield return new(Release, version, null); }
        yield return new(LocalDev, "65535.1.2.3", [65535, 1, 2, 3]);
        yield return new(LocalDev, "65535.0.0.0", [65535, 0, 0, 0]);
        yield return new(LocalDev, "65535.65534.65534.65534", [65535, 65534, 65534, 65534]);
        foreach (string version in new[]
        {
            "65535.1.2", "65535.1.2.3.4", "65535.65535.2.3", "65535.1.65535.3", "65535.1.2.65535", "65535.1.2.65536", "65535.01.2.3",
            "65535.+1.2.3", "65535.1.2.3\n", "65534.1.2.3", "1.2.3", "1.2.3.0", "1.2.3-nightly.4", "65535.1.2.3-nightly.4",
            "65535.1.2-nightly.4", "",
        }) { yield return new(LocalDev, version, null); }
    }

    // Manifest text, each signed as it stands unless a signature is given.
    private void Texts(string domain, string name)
    {
        string manifest = Manifest(domain, KeyOf(domain)), revision = new('a', 40), digest = NativeCanonical.Digest(Installer);
        byte[] signature = Sign(KeyOf(domain), domain, manifest);
        void Case(string what, string? reason, string from, string to, byte[]? signed = null)
        {
            Assert.True(from.Length == 0 || manifest.Contains(from, StringComparison.Ordinal));
            string text = from.Length == 0 ? to : manifest.Replace(from, to, StringComparison.Ordinal);
            Add(name + ", " + what, domain, text, reason, signed);
        }
        const string product = "\"product\":\"OpenBlade\"", sequence = "\"sequence\":1,";
        string size = "\"installerSize\":" + Installer.Length;
        Case("changed manifest", "SignatureInvalid", revision, new string('a', 39) + "b", signature);
        Case("changed installer digest in the manifest", "SignatureInvalid", digest, NativeCanonical.Digest("other"u8), signature);
        Case("unknown field", "ManifestInvalid", "{", "{\"extra\":1,");
        Case("duplicated member", "ManifestInvalid", product, product + "," + product);
        Case("member that differs by case", "ManifestInvalid", product, product + ",\"Product\":\"OpenBlade\"");
        Case("missing member", "ManifestInvalid", product + ",", "");
        Case("members in another order", "ManifestNotCanonical", "", "{" + sequence + manifest.Replace(sequence, "", StringComparison.Ordinal)[1..]);
        Case("white space", "ManifestNotCanonical", "{", "{ ");
        Case("final line break", "ManifestNotCanonical", "}", "}\n");
        Case("byte-order mark", "ManifestInvalid", "{", "\uFEFF{");
        Case("escaped text", "ManifestNotCanonical", product, "\"product\":\"\\u004fpenBlade\"");
        Case("oversize", "ManifestSizeInvalid", "", manifest.PadRight(4097));
        Case("largest size but not canonical", "ManifestNotCanonical", "", manifest.PadRight(4096));
        Case("empty manifest", "ManifestSizeInvalid", "", "");
        Case("sequence zero", "ManifestInvalid", sequence, "\"sequence\":0,");
        Case("largest sequence", null, sequence, "\"sequence\":9223372036854775807,");
        foreach (string value in new[] { "9223372036854775808", "-1", "1.0", "1e0", "\"1\"", "null" })
        { Case("sequence " + value, "ManifestInvalid", sequence, $"\"sequence\":{value},"); }
        Case("installer size zero", "ManifestInvalid", size, "\"installerSize\":0");
        Case("installer over 1 GiB", "ManifestInvalid", size, "\"installerSize\":1073741825");
        Case("revision with a line break", "ManifestInvalid", revision, revision + "\\n");
        Case("installer digest with a line break", "ManifestInvalid", digest, digest + "\\n");
        byte[] changed = [.. signature];
        changed[0] ^= 1;
        Case("changed signature", "SignatureInvalid", "", manifest, changed);
        Case("short signature", "SignatureLengthInvalid", "", manifest, signature[..63]);
        Case("long signature", "SignatureLengthInvalid", "", manifest, [.. signature, 0]);
    }

    private void Records()
    {
        string manifest = Manifest(Release, "signing"), record = ReleaseRecord("signing");
        foreach (var (name, changed) in new[]
        {
            ("another policy", ReleaseRecord("signing", (2, "offline-policy"))),
            ("an enrollment digest", ReleaseRecord("signing", (5, new string('a', 64)))),
            ("a LocalDev installation", ReleaseRecord("signing", (1, Computer))),
            ("the spare key's ID", ReleaseRecord("signing", (3, Id("spare")))),
            ("the spare key's value", ReleaseRecord("signing", (4, Spki("spare")))),
            ("unknown domain", ReleaseRecord("signing", (0, "Stable"))),
            ("domain in lower case", ReleaseRecord("signing", (0, "release"))),
            ("extra line", record + "\n"),
            ("no final line break", record[..^1]),
            ("CRLF", record.Replace("\n", "\r\n", StringComparison.Ordinal)),
            ("empty", ""),
            ("another schema", record.Replace(".v1", ".v2", StringComparison.Ordinal)),
        }) { Add("release record, " + name, null, "Projection", changed, manifest, Sign("signing", Release, manifest)); }
    }
}
