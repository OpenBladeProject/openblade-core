using System.Security.Cryptography;
using System.Text;
using System.Text.Json.Nodes;

namespace OpenBlade.Platform.Tests;

// The native admission of the PawnIO layout before 2.1.0
// (tools/openblade-windows-host/src/pawnio/legacy.rs and
// driver_trust.rs) replays what these managed members answer. Every row runs
// through injected parts; no service, device or signature is read.
public sealed class LegacyPawnIoNativeVectorsTests
{
    private const string Vectors = "legacy-pawnio-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_LEGACY_PAWNIO_VECTORS";
    private const uint NoSuchDevnode = 0x0D;
    private const int NoSignature = unchecked((int)0x800B0100);

    private const string Comment =
        "Recorded by LegacyPawnIoNativeVectorsTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_LEGACY_PAWNIO_VECTORS set to this directory. paths: "
        + "PawnIoRuntimeAdmission.ResolveLegacyDriverPath. signatures: WindowsDriverApiTrust.RequireSignatureFrom, "
        + "where an index past the listed signatures has none and queries counts the calls. bindings: "
        + "PawnIoRuntimeAdmission.VerifyLegacyBinding, where located gives the Configuration Manager result of an "
        + "instance, an unlisted one is absent, and queried lists the calls. missing: RequireLegacyDriverFile. "
        + "error is the exception's message, or null.";

    private static readonly string[] Sections = ["paths", "signatures", "bindings", "missing"];

    [Fact]
    public void NativeLegacyPawnIoVectors_MatchManagedAdmission()
    {
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        bool record = !string.IsNullOrEmpty(output);
        string file = Path.Combine(record ? output! : AppContext.BaseDirectory, Vectors);
        JsonObject vectors = JsonNode.Parse(File.ReadAllText(file))!.AsObject();
        var recorded = new Dictionary<string, string[]>();
        foreach (string section in Sections)
        {
            recorded[section] = [.. vectors[section]!.AsArray().Select(row => Observe(section, row!.AsObject()))];
        }

        if (record)
        {
            var text = new StringBuilder("{\n\"comment\":").Append(JsonValue.Create(Comment).ToJsonString());
            foreach (string section in Sections)
            {
                text.Append(",\n\"").Append(section).Append("\":[\n").AppendJoin(",\n", recorded[section]).Append("\n]");
            }
            File.WriteAllText(file, text.Append("\n}\n").ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }

        Assert.Equal(Comment, (string)vectors["comment"]!);
        foreach (string section in Sections)
        {
            Assert.NotEmpty(recorded[section]);
            Assert.Equal(vectors[section]!.AsArray().Select(row => row!.ToJsonString()), recorded[section]);
        }
    }

    // The row's inputs with managed's observed answer, in a fixed order.
    private static string Observe(string section, JsonObject row)
    {
        var observed = new JsonObject();
        foreach (string input in Inputs(section)) { observed[input] = row[input]!.DeepClone(); }
        switch (section)
        {
            case "paths":
                string? driver = null;
                string? unresolved = Error(() => driver = PawnIoRuntimeAdmission.ResolveLegacyDriverPath(
                    (uint)row["service_type"]!, (uint)row["start_type"]!, (string)row["image_path"]!,
                    (string)row["windows"]!, (string)row["program_files"]!));
                observed["driver"] = driver;
                observed["error"] = unresolved;
                break;
            case "signatures":
                JsonArray signatures = row["signatures"]!.AsArray();
                uint queries = 0;
                observed["error"] = Error(() => WindowsDriverApiTrust.RequireSignatureFrom(
                    [.. row["publishers"]!.AsArray().Select(publisher => (string)publisher!)], index =>
                    {
                        Assert.Equal(queries++, index);
                        return index < signatures.Count
                            ? ((int)signatures[(int)index]!["status"]!, (string?)signatures[(int)index]!["publisher"])
                            : (NoSignature, null);
                    }));
                observed["queries"] = queries;
                break;
            case "bindings":
                var queried = new JsonArray();
                uint Locate(string id, out uint node)
                {
                    queried.Add(id);
                    node = 1;
                    return (uint?)row["located"]![id] ?? NoSuchDevnode;
                }
                observed["error"] = Error(() => PawnIoRuntimeAdmission.VerifyLegacyBinding(
                    [.. row["instances"]!.AsArray().Select(instance => (string)instance!)], Locate, default));
                observed["queried"] = queried;
                break;
            case "missing":
                observed["error"] = Error(() => PawnIoRuntimeAdmission.RequireLegacyDriverFile((string)row["driver"]!));
                break;
        }
        return observed.ToJsonString();
    }

    private static string[] Inputs(string section) => section switch
    {
        "paths" => ["service_type", "start_type", "image_path", "windows", "program_files"],
        "signatures" => ["publishers", "signatures"],
        "bindings" => ["instances", "located"],
        _ => ["driver"],
    };

    private static string? Error(Action action)
    {
        try
        {
            action();
            return null;
        }
        catch (Exception exception) when (exception is InvalidDataException or CryptographicException)
        {
            return exception.Message;
        }
    }
}
