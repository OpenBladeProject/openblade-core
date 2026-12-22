using System.Security.Principal;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Session;

namespace OpenBlade.SessionAgent.Tests;

// The names that keep one Session Agent per sign-in are pinned against managed:
// the four pipes Program.RunAsync owns before it starts, and the event Setup
// and the Tray stop an Agent with. The Rust tests of pipe and sign_in_lease
// read the same file.
public sealed class SessionAgentLeaseNativeVectorTests
{
    private const string VectorFile = "session-lease-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_SESSION_LEASE_VECTORS";
    private static readonly JsonSerializerOptions Readable = new() { Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };

    private const string Comment =
        "Recorded by SessionAgentLeaseNativeVectorTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_SESSION_LEASE_VECTORS set to this directory. A sign-in row "
        + "holds the pipe names SessionAgentPipeEndpoint and SessionBatteryPipeEndpoint derive for a "
        + "user SID and session. An image row holds the shutdown event name "
        + "SessionAgentShutdownEndpoint derives for an executable path.";

    private static readonly (string Sid, int Session)[] SignIns =
    [
        ("S-1-5-21-1004336348-1177238915-682003330-1001", 1),
        // A second session of the same user, and another user in the first one.
        ("S-1-5-21-1004336348-1177238915-682003330-1001", 2),
        ("S-1-5-21-1004336348-1177238915-682003330-1002", 1),
        ("S-1-5-21-0-0-0-500", 0),
        ("S-1-12-1-1234567890-1234567890-1234567890-1234567890", 2147483647),
    ];

    // Case is ignored. The later paths hold letters whose full uppercase is
    // longer than one character or which .NET leaves alone.
    private static readonly string[] Images =
    [
        @"C:\Program Files\OpenBlade\OpenBlade.SessionAgent.exe",
        @"c:\program files\openblade\openblade.sessionagent.EXE",
        @"C:\ProgramData\OpenBlade.NativeEpochs\00000001\app\OpenBlade.SessionAgent.Native.exe",
        @"D:\Größe\ÿ é ж\Agent.exe",
        "D:\\\u0149 \uFB01 \u0390\\Agent.exe",
        "D:\\\u0131 \u0130 \u017F \u212A \u01C5 \u01C6\\Agent.exe",
        "D:\\\U00010428\\Agent.exe",
    ];

    [Fact]
    public void NativeVectors_MatchManagedPipeAndShutdownNames()
    {
        var text = new StringBuilder("{\n\"comment\":")
            .Append(Row(Comment))
            .Append(",\n\"signIns\":[\n")
            .AppendJoin(",\n", SignIns.Select(row => Row(SignIn(row.Sid, row.Session))))
            .Append("\n],\n\"images\":[\n")
            .AppendJoin(",\n", Images.Select(path => Row(new JsonObject
            {
                ["path"] = path,
                ["stop"] = SessionAgentShutdownEndpoint.ForExecutablePath(path),
            })))
            .Append("\n]\n}\n");

        string? output = Environment.GetEnvironmentVariable(Regenerate);
        if (!string.IsNullOrEmpty(output))
        {
            File.WriteAllText(
                Path.Combine(output, VectorFile),
                text.ToString(),
                new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }

        string recorded = File.ReadAllText(Path.Combine(AppContext.BaseDirectory, VectorFile));
        Assert.Equal(text.ToString(), recorded.ReplaceLineEndings("\n"));
    }

    private static JsonObject SignIn(string sid, int session)
    {
        var user = new SecurityIdentifier(sid);
        return new JsonObject
        {
            ["sid"] = sid,
            ["session"] = session,
            ["display"] = SessionAgentPipeEndpoint.Create(user, session).PipeName,
            ["gpu"] = SessionAgentPipeEndpoint.CreateGpu(user, session).PipeName,
            ["audio"] = SessionAgentPipeEndpoint.CreateAudio(user, session).PipeName,
            ["battery"] = SessionBatteryPipeEndpoint.Create(user, session).PipeName,
        };
    }

    private static string Row(JsonNode node) => node.ToJsonString(Readable);
}
