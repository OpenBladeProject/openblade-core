using System.Globalization;
using System.Text;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// The native Razer-driver journal reader and keyboard-driver status file are
// pinned against the managed classes they port: DriverOwnershipJournalReader
// (Read and AllowsWindowsBackend) and KeyboardDriverStatusStore.Write with its
// function-row projection. Every row holds its inputs and the managed outputs;
// openblade-windows-host replays the same file. A file's line feeds are written
// as <LF> and its byte order mark as <BOM>.
public sealed class SnapTapDriverJournalNativeVectorTests
{
    private const string VectorFile = "snap-tap-driver-journal-vectors.txt";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_SNAP_TAP_DRIVER_JOURNAL_VECTORS";
    private const string SnapFile = "snaptap-driver-ownership.json";
    private const string RowFile = "function-row-driver-ownership.json";
    private const string Boot = "2026-01-01T00:00:00.0000000Z";
    private const string Earlier = "2025-12-31T23:59:59.9999999Z";
    private const string Later = "2026-02-01T00:00:00.0000000Z";

    [Fact]
    public void NativeVectors_MatchManagedDriverJournal()
    {
        string recorded = Record();
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        if (!string.IsNullOrEmpty(output))
        {
            File.WriteAllText(Path.Combine(output, VectorFile), recorded, new UTF8Encoding(false));
            return;
        }
        string expected = File.ReadAllText(Path.Combine(AppContext.BaseDirectory, VectorFile)).ReplaceLineEndings("\n");
        Assert.Equal(expected, recorded);
    }

    private static string Record()
    {
        var text = new StringBuilder();
        text.Append("# Recorded by SnapTapDriverJournalNativeVectorTests; regenerate with ")
            .Append(Regenerate).Append(" set to this directory.\n");
        WithDirectory(directory =>
        {
            RecordRead(text, directory);
            RecordAllow(text, directory);
            RecordStatus(text, directory);
        });
        return text.ToString();
    }

    private static string Hook(byte fill = 0) =>
        Convert.ToBase64String(Enumerable.Repeat(fill, RazerSnapTapDriverProtocol.HookRecordLength).ToArray());

    private static string Journal(string boot = $"\"{Boot}\"", string hooks = "[]", string? features = "1",
        string? pid = "1234", string? created = "\"2026-01-01T00:05:00+00:00\"", string latched = "false")
    {
        var members = new List<string> { $"\"BootIdentity\":{boot}", $"\"BaselineHooks\":{hooks}" };
        if (features is not null) { members.Add($"\"Features\":{features}"); }
        if (pid is not null) { members.Add($"\"SupervisorProcessId\":{pid}"); }
        if (created is not null) { members.Add($"\"CreatedAt\":{created}"); }
        members.Add($"\"Latched\":{latched}");
        return "{" + string.Join(',', members) + "}";
    }

    // DriverOwnershipJournalReader.Read of one file: "ok" with the bound
    // features, boot, process id and latch, or "error" for anything it throws.
    private static void RecordRead(StringBuilder text, string directory)
    {
        text.Append("# read|case|file|json|outcome (ok:features:boot:pid:latched or error)\n");
        static string Nested(int depth) => new string('[', depth) + new string(']', depth);
        (string Case, string File, string Json)[] cases =
        [
            ("managed", SnapFile, Journal()),
            ("combined", SnapFile, Journal(features: "3")),
            ("row-only-in-snap-file", SnapFile, Journal(features: "2")),
            ("none-in-snap-file", SnapFile, Journal(features: "0")),
            ("undefined-in-snap-file", SnapFile, Journal(features: "4")),
            ("negative-features", SnapFile, Journal(features: "-1")),
            ("features-string", SnapFile, Journal(features: "\"SnapTap\"")),
            ("features-fraction", SnapFile, Journal(features: "1.0")),
            ("features-exponent", SnapFile, Journal(features: "1e0")),
            ("features-null", SnapFile, Journal(features: "null")),
            ("features-missing-legacy", SnapFile, Journal(features: null, pid: null, created: null)),
            ("features-lowercase-member", SnapFile, Journal(features: null).Replace("{", "{\"features\":2,", StringComparison.Ordinal)),
            ("duplicate-features-last-snap", SnapFile, Journal(features: "2").Replace("}", ",\"Features\":1}", StringComparison.Ordinal)),
            ("duplicate-features-last-row", SnapFile, Journal(features: "1").Replace("}", ",\"Features\":2}", StringComparison.Ordinal)),
            ("duplicate-boot-mistyped-first", SnapFile, Journal().Replace("{", "{\"BootIdentity\":5,", StringComparison.Ordinal)),
            ("duplicate-boot-valid-later-first", SnapFile, Journal().Replace("{", "{\"BootIdentity\":\"2026-02-01T00:00:00.0000000Z\",", StringComparison.Ordinal)),
            ("duplicate-hooks-mistyped-first", SnapFile, Journal().Replace("{", "{\"BaselineHooks\":\"x\",", StringComparison.Ordinal)),
            ("duplicate-hooks-bad-base64-first", SnapFile, Journal().Replace("{", "{\"BaselineHooks\":[\"!\"],", StringComparison.Ordinal)),
            ("duplicate-features-null-first", SnapFile, Journal().Replace("{", "{\"Features\":null,", StringComparison.Ordinal)),
            ("duplicate-features-escaped-name-first", SnapFile, Journal().Replace("{", "{\"Feat\\u0075res\":\"SnapTap\",", StringComparison.Ordinal)),
            ("duplicate-pid-overflow-first", SnapFile, Journal().Replace("{", "{\"SupervisorProcessId\":2147483648,", StringComparison.Ordinal)),
            ("duplicate-created-mistyped-first", SnapFile, Journal().Replace("{", "{\"CreatedAt\":\"yesterday\",", StringComparison.Ordinal)),
            ("duplicate-latched-mistyped-first", SnapFile, Journal().Replace("{", "{\"Latched\":\"x\",", StringComparison.Ordinal)),
            ("duplicate-unknown-member", SnapFile, Journal().Replace("{", "{\"Extra\":1,\"Extra\":2,", StringComparison.Ordinal)),
            ("row", RowFile, Journal(features: "2")),
            ("snap-in-row-file", RowFile, Journal(features: "1")),
            ("combined-in-row-file", RowFile, Journal(features: "3")),
            ("legacy-in-row-file", RowFile, Journal(features: null)),
            ("boot-missing", SnapFile, Journal().Replace($"\"BootIdentity\":\"{Boot}\",", "", StringComparison.Ordinal)),
            ("boot-null", SnapFile, Journal(boot: "null")),
            ("boot-number", SnapFile, Journal(boot: "20260101")),
            ("boot-seconds", SnapFile, Journal(boot: "\"2026-01-01T00:00:00Z\"")),
            ("boot-three-digits", SnapFile, Journal(boot: "\"2026-01-01T00:00:00.000Z\"")),
            ("boot-offset", SnapFile, Journal(boot: "\"2026-01-01T00:00:00.0000000+00:00\"")),
            ("boot-unspecified", SnapFile, Journal(boot: "\"2026-01-01T00:00:00.0000000\"")),
            ("boot-lowercase-z", SnapFile, Journal(boot: "\"2026-01-01T00:00:00.0000000z\"")),
            ("boot-before-epoch", SnapFile, Journal(boot: "\"1969-12-31T23:59:59.9999999Z\"")),
            ("boot-epoch", SnapFile, Journal(boot: "\"1970-01-01T00:00:00.0000000Z\"")),
            ("boot-future", SnapFile, Journal(boot: "\"2999-01-01T00:00:00.0000000Z\"")),
            ("boot-escaped", SnapFile, Journal(boot: "\"2026-01-01T00:00:00.0000000\\u005A\"")),
            ("hooks-missing", SnapFile, Journal().Replace("\"BaselineHooks\":[],", "", StringComparison.Ordinal)),
            ("hooks-null", SnapFile, Journal(hooks: "null")),
            ("hooks-record", SnapFile, Journal(hooks: $"[\"{Hook(1)}\"]")),
            ("hooks-two-records", SnapFile, Journal(hooks: $"[\"{Hook(1)}\",\"{Hook(2)}\"]")),
            ("hooks-null-record", SnapFile, Journal(hooks: "[null]")),
            ("hooks-short-record", SnapFile, Journal(hooks: "[\"AAAA\"]")),
            ("hooks-empty-record", SnapFile, Journal(hooks: "[\"\"]")),
            ("hooks-long-record", SnapFile, Journal(hooks: $"[\"{Convert.ToBase64String(new byte[RazerSnapTapDriverProtocol.HookRecordLength + 1])}\"]")),
            ("hooks-unpadded", SnapFile, Journal(hooks: $"[\"{Hook(1).TrimEnd('=')}\"]")),
            ("hooks-whitespace", SnapFile, Journal(hooks: $"[\"{Hook(1).Insert(8, " ")}\"]")),
            ("hooks-escaped-tab", SnapFile, Journal(hooks: $"[\"{Hook(1).Insert(8, "\\t")}\"]")),
            ("hooks-escaped-newlines", SnapFile, Journal(hooks: $"[\"{Hook(1).Insert(8, "\\r\\n")}\"]")),
            ("hooks-trailing-space", SnapFile, Journal(hooks: $"[\"{Hook(1)} \"]")),
            ("hooks-inner-padding", SnapFile, Journal(hooks: $"[\"AA==AAAA\"]")),
            ("hooks-unused-bits", SnapFile, Journal(hooks: $"[\"{Hook(1)[..^3]}R==\"]")),
            ("hooks-escaped-letter", SnapFile, Journal(hooks: $"[\"\\u0041{Hook(0).Substring(1)}\"]")),
            ("hooks-url-alphabet", SnapFile, Journal(hooks: $"[\"{Hook(0xFB).Replace('+', '-').Replace('/', '_')}\"]")),
            ("hooks-standard-alphabet", SnapFile, Journal(hooks: $"[\"{Hook(0xFB)}\"]")),
            ("hooks-number", SnapFile, Journal(hooks: "[1]")),
            ("hooks-object", SnapFile, Journal(hooks: "{}")),
            ("pid-without-created", SnapFile, Journal(created: null)),
            ("created-without-pid", SnapFile, Journal(pid: null)),
            ("pid-and-created-null", SnapFile, Journal(pid: "null", created: "null")),
            ("pid-zero", SnapFile, Journal(pid: "0")),
            ("pid-negative", SnapFile, Journal(pid: "-1")),
            ("pid-maximum", SnapFile, Journal(pid: "2147483647")),
            ("pid-overflow", SnapFile, Journal(pid: "2147483648")),
            ("pid-string", SnapFile, Journal(pid: "\"1234\"")),
            ("pid-fraction", SnapFile, Journal(pid: "1234.0")),
            ("created-fraction", SnapFile, Journal(created: "\"2026-01-01T00:05:00.1234567+00:00\"")),
            ("created-zulu", SnapFile, Journal(created: "\"2026-01-01T00:05:00Z\"")),
            ("created-offset", SnapFile, Journal(created: "\"2026-01-01T01:35:00+01:30\"")),
            ("created-unspecified", SnapFile, Journal(created: "\"2026-01-01T00:05:00\"")),
            ("created-text", SnapFile, Journal(created: "\"yesterday\"")),
            ("created-number", SnapFile, Journal(created: "1")),
            ("created-text-without-pid", SnapFile, Journal(pid: null, created: "\"yesterday\"")),
            ("created-date-only", SnapFile, Journal(created: "\"2026-01-01\"")),
            ("created-minutes-only", SnapFile, Journal(created: "\"2026-01-01T00:05Z\"")),
            ("created-hour-offset", SnapFile, Journal(created: "\"2026-01-01T00:05:00+00\"")),
            ("created-eight-digits", SnapFile, Journal(created: "\"2026-01-01T00:05:00.12345678Z\"")),
            ("created-no-digits", SnapFile, Journal(created: "\"2026-01-01T00:05:00.Z\"")),
            ("latched", SnapFile, Journal(latched: "true")),
            ("latched-null", SnapFile, Journal(latched: "null")),
            ("latched-string", SnapFile, Journal(latched: "\"true\"")),
            ("latched-missing", SnapFile, Journal().Replace(",\"Latched\":false", "", StringComparison.Ordinal)),
            ("extra-member", SnapFile, Journal().Replace("{", "{\"Extra\":[1,{\"x\":null}],", StringComparison.Ordinal)),
            ("extra-lone-surrogate", SnapFile, Journal().Replace("}", ",\"Extra\":\"\\ud800\"}", StringComparison.Ordinal)),
            ("nested-63-extra-member", SnapFile, Journal().Replace("{", "{\"Extra\":" + Nested(63) + ",", StringComparison.Ordinal)),
            ("nested-64-extra-member", SnapFile, Journal().Replace("{", "{\"Extra\":" + Nested(64) + ",", StringComparison.Ordinal)),
            ("nested-70-extra-member", SnapFile, Journal().Replace("{", "{\"Extra\":" + Nested(70) + ",", StringComparison.Ordinal)),
            ("whitespace", SnapFile, " \n" + Journal() + " \n"),
            ("byte-order-mark", SnapFile, "\uFEFF" + Journal()),
            ("trailing-text", SnapFile, Journal() + "x"),
            ("truncated", SnapFile, Journal()[..^1]),
            ("trailing-comma", SnapFile, Journal().Replace("}", ",}", StringComparison.Ordinal)),
            ("comment", SnapFile, "/*c*/" + Journal()),
            ("empty-object", SnapFile, "{}"),
            ("null", SnapFile, "null"),
            ("array", SnapFile, "[]"),
            ("number", SnapFile, "1"),
            ("empty", SnapFile, ""),
        ];
        foreach ((string label, string file, string json) in cases)
        {
            string path = Path.Combine(directory, file);
            File.WriteAllText(path, json, new UTF8Encoding(false));
            string outcome;
            try
            {
                SnapTapDriverSupervisor.OwnershipJournal marker = DriverOwnershipJournalReader.Read(path)!;
                outcome = string.Create(CultureInfo.InvariantCulture,
                    $"ok:{(int)marker.Features}:{marker.BootIdentity}:{marker.SupervisorProcessId?.ToString(CultureInfo.InvariantCulture) ?? "~"}:{Bit(marker.Latched)}:{marker.BaselineHooks.Length}");
            }
            catch (Exception exception) when (DriverOwnershipJournalReader.IsObservationException(exception))
            {
                outcome = "error";
            }
            File.Delete(path);
            Assert.DoesNotContain('|', json);
            text.Append(CultureInfo.InvariantCulture,
                $"read|{label}|{file}|{Escape(json)}|{outcome}\n");
        }
        string missing = Path.Combine(directory, "absent", SnapFile);
        text.Append(CultureInfo.InvariantCulture,
            $"read|missing-directory|absent|-|{(DriverOwnershipJournalReader.Read(missing) is null ? "none" : "ok")}\n");
    }

    // AllowsWindowsBackend over both files: "allow", "refuse", or "error" for
    // anything it throws. A '!' boot is a boot reader that throws; '-' is no file.
    private static void RecordAllow(StringBuilder text, string directory)
    {
        text.Append("# allow|feature|snaptap file|function-row file|current boot|boot read|decision\n");
        string Snap(string features, string boot = Boot) => Journal(boot: $"\"{boot}\"", features: features);
        string Row(string boot = Boot) => Journal(boot: $"\"{boot}\"", features: "2");
        (string Snap, string Row, string Current)[] files =
        [
            ("-", "-", Boot),
            ("-", "-", "!"),
            (Snap("1"), "-", Boot),
            (Snap("1"), "-", Later),
            (Snap("1", Later), "-", Boot),
            (Snap("1", Earlier), "-", Boot),
            (Snap("1"), "-", "!"),
            (Snap("1"), "-", "garbage"),
            (Snap("1"), "-", "2026-02-01T00:00:00Z"),
            (Snap("3"), "-", Boot),
            (Snap("3"), "-", Later),
            (Journal(features: null, pid: null, created: null), "-", Boot),
            (Journal(features: null, pid: null, created: null), "-", Later),
            ("-", Row(), Boot),
            ("-", Row(), Later),
            ("-", Row(), "!"),
            ("-", Row(Later), Boot),
            (Snap("1"), Row(), Later),
            (Snap("3"), Row(Earlier), Boot),
            (Snap("3", Earlier), Row(), Boot),
            (Snap("3", Earlier), Row(Earlier), Boot),
            (Snap("1"), Row(Earlier), Boot),
            ("{}", "-", Boot),
            ("-", "{}", Boot),
            (Snap("2"), "-", Later),
            ("-", Snap("1"), Later),
            ("{}", Row(Earlier), Boot),
            (Snap("1", Earlier), "{}", Boot),
            (Journal(boot: "null"), "-", Boot),
        ];
        foreach (KeyboardDriverFeatures feature in new[] { KeyboardDriverFeatures.SnapTap, KeyboardDriverFeatures.FunctionRow })
        {
            foreach ((string snap, string row, string current) in files)
            {
                Write(directory, SnapFile, snap);
                Write(directory, RowFile, row);
                bool read = false;
                string decision;
                try
                {
                    decision = DriverOwnershipJournalReader.AllowsWindowsBackend(directory, feature, () =>
                    {
                        read = true;
                        return current == "!" ? throw new InvalidOperationException("Windows boot identity is unavailable.") : current;
                    }) ? "allow" : "refuse";
                }
                catch (Exception exception) when (DriverOwnershipJournalReader.IsObservationException(exception))
                {
                    decision = "error";
                }
                text.Append(CultureInfo.InvariantCulture,
                    $"allow|{feature}|{Escape(snap)}|{Escape(row)}|{current}|{Bit(read)}|{decision}\n");
            }
        }
        Write(directory, SnapFile, "-");
        Write(directory, RowFile, "-");
    }

    // KeyboardDriverStatusStore.Write's three files for one status, feature
    // set and Fn observation; '-' is a file it did not write. A failure is
    // Component,Operation,Stage,Reason,MayHaveSubmitted,NativeErrorCode per node.
    private static void RecordStatus(StringBuilder text, string directory)
    {
        text.Append("# status|features|fn known|state|updatedAt|processId|driver model|experimental|failure chain|joint file|snaptap file|function-row file\n");
        const string Model = "Blade 16 - RZ09-0581";
        (SnapTapRuntimeState State, string UpdatedAt, int ProcessId, string? Model, bool Experimental, string Failure)[] statuses =
        [
            (SnapTapRuntimeState.Off, "2026-12-17T07:08:09+00:00", 0, null, false, "-"),
            (SnapTapRuntimeState.Starting, "2026-12-17T07:08:09.5+00:00", 4321, null, false, "-"),
            (SnapTapRuntimeState.Armed, "2026-12-17T07:08:09.1234567+00:00", 4321, Model, false, "-"),
            (SnapTapRuntimeState.Active, "2026-12-17T07:08:09+00:00", 4321, Model, true, "-"),
            (SnapTapRuntimeState.WaitingForRelease, "2026-12-17T07:08:09+00:00", 4321, Model, true, "-"),
            (SnapTapRuntimeState.Paused, "2026-12-17T07:08:09+00:00", 4321, Model, false,
                "SnapTapWorker,DriverLoop,InputDesktop,InputDesktopUnavailable,0,-"),
            (SnapTapRuntimeState.DriverMissing, "2026-12-17T07:08:09+00:00", 0, null, false,
                "SnapTapCoordinator,ObserveChild,ProcessExit,TerminalStatusUnavailable,0,-"),
            (SnapTapRuntimeState.ManualDriverSetupRequired, "2026-12-17T07:08:09+00:00", 4321, "Blade 15 Base Model (Early 2020) - RZ09-0328", true, "-"),
            (SnapTapRuntimeState.UnsupportedModel, "2026-12-17T07:08:09+00:00", 4321, null, false, "-"),
            (SnapTapRuntimeState.RecoveryRequired, "2026-12-17T07:08:09+00:00", 4321, Model, true,
                "SnapTapWorker,HookSession,HookReadback,HookReadbackFailed,1,->SnapTapWorker,HookSession,Read,DriverRequestFailed,0,31"),
            (SnapTapRuntimeState.WaitingForFunctionKey, "2026-12-17T07:08:09+00:00", 4321, Model, true, "-"),
        ];
        string joint = Path.Combine(directory, "joint.json");
        string snap = Path.Combine(directory, "snap.json");
        string row = Path.Combine(directory, "row.json");
        foreach (KeyboardDriverFeatures features in new[]
        {
            KeyboardDriverFeatures.None, KeyboardDriverFeatures.SnapTap, KeyboardDriverFeatures.FunctionRow,
            KeyboardDriverFeatures.SnapTap | KeyboardDriverFeatures.FunctionRow,
        })
        {
            foreach (bool known in new[] { false, true })
            {
                KeyboardDriverStatusStore.SetFunctionKeyKnown(known);
                foreach ((SnapTapRuntimeState state, string updatedAt, int processId, string? model, bool experimental, string failure) in statuses)
                {
                    foreach (string path in new[] { joint, snap, row })
                    {
                        File.Delete(path);
                    }
                    // The backend is replaced: the driver files never carry WindowsHook.
                    var status = new SnapTapRuntimeStatus(state,
                        DateTimeOffset.Parse(updatedAt, CultureInfo.InvariantCulture), processId, model, experimental,
                        Failure(failure))
                    {
                        Backend = KeyboardInputBackend.WindowsHook,
                    };
                    KeyboardDriverStatusStore.Write(status, features, joint, snap, row);
                    text.Append(CultureInfo.InvariantCulture,
                        $"status|{(int)features}|{Bit(known)}|{state}|{updatedAt}|{processId}|{model ?? "~"}|{Bit(experimental)}|{failure}|{Content(joint)}|{Content(snap)}|{Content(row)}\n");
                }
            }
        }
        KeyboardDriverStatusStore.SetFunctionKeyKnown(false);
    }

    private static string Content(string path)
    {
        if (!File.Exists(path)) { return "-"; }
        string file = File.ReadAllText(path, Encoding.UTF8);
        Assert.DoesNotContain('\n', file);
        Assert.DoesNotContain('|', file);
        return file;
    }

    private static void Write(string directory, string name, string content)
    {
        string path = Path.Combine(directory, name);
        if (content == "-") { File.Delete(path); }
        else { File.WriteAllText(path, content, new UTF8Encoding(false)); }
    }

    private static DiagnosticFailure? Failure(string chain)
    {
        if (chain == "-")
        {
            return null;
        }
        DiagnosticFailure? failure = null;
        foreach (string node in chain.Split('>').Reverse())
        {
            string[] part = node.Split(',');
            failure = new DiagnosticFailure(part[0], part[1], part[2], part[3], part[4] == "1",
                NativeErrorCode: part[5] == "-" ? null : int.Parse(part[5], CultureInfo.InvariantCulture),
                Cause: failure);
        }
        return failure;
    }

    private static string Escape(string json) => json
        .Replace("\n", "<LF>", StringComparison.Ordinal)
        .Replace("\uFEFF", "<BOM>", StringComparison.Ordinal);

    private static string Bit(bool value) => value ? "1" : "0";

    private static void WithDirectory(Action<string> action)
    {
        string directory = Path.Combine(Path.GetTempPath(), "openblade-driver-journal-vectors-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(directory);
        try { action(directory); }
        finally { Directory.Delete(directory, recursive: true); }
    }
}
