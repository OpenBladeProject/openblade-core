using System.Text;
using System.Text.Json.Nodes;

namespace OpenBlade.Platform.Tests;

// The native driver path rules (tools/openblade-windows-host/src/driver_trust/paths.rs)
// are pinned against .NET's own Path, which every managed driver trust and
// PawnIO path check calls. The rows open no file: each names a path only.
public sealed class DriverPathNativeVectorsTests
{
    private const string Vectors = "driver-path-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_DRIVER_PATH_VECTORS";

    private const string Comment =
        "Recorded by DriverPathNativeVectorsTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_DRIVER_PATH_VECTORS set to this directory. A row records "
        + "Path.IsPathFullyQualified (qualified) and Path.GetFullPath (full) of its path. refused is "
        + "written by hand and names why native full_path gives no path: relative (GetFullPath would use "
        + "the current drive or directory, so full is not recorded), notDrive (a UNC or device path) or "
        + "trimmed (Windows drops periods or spaces that end a segment, so the spelling names another "
        + "file to the kernel). DOS device names are left out, because Windows versions differ on them.";

    [Fact]
    public void NativeDriverPathVectors_MatchDotNetPath()
    {
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        bool record = !string.IsNullOrEmpty(output);
        string file = Path.Combine(record ? output! : AppContext.BaseDirectory, Vectors);
        JsonObject vectors = JsonNode.Parse(File.ReadAllText(file))!.AsObject();
        JsonObject[] rows = [.. vectors["paths"]!.AsArray().Select(row => row!.AsObject())];
        var recorded = new List<JsonObject>();
        foreach (JsonObject row in rows)
        {
            string path = (string)row["path"]!;
            string? refused = (string?)row["refused"];
            var observed = new JsonObject { ["path"] = path };
            if (refused is not null) { observed["refused"] = refused; }
            observed["qualified"] = Path.IsPathFullyQualified(path);
            if (refused != "relative") { observed["full"] = Path.GetFullPath(path); }
            recorded.Add(observed);
        }

        if (record)
        {
            string text = new StringBuilder("{\n\"comment\":").Append(JsonValue.Create(Comment).ToJsonString())
                .Append(",\n\"paths\":[\n").AppendJoin(",\n", recorded.Select(row => row.ToJsonString()))
                .Append("\n]\n}\n").ToString();
            File.WriteAllText(file, text, new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }

        Assert.Equal(Comment, (string)vectors["comment"]!);
        Assert.Equal(rows.Length, rows.Select(row => (string)row["path"]!).Distinct(StringComparer.Ordinal).Count());
        Assert.Equal(rows.Select(row => row.ToJsonString()), recorded.Select(row => row.ToJsonString()));
    }
}
