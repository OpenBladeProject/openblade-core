using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Protocol.Tests;

// The setters this port sends for one fan request from every ordinary thermal state and
// power source. The native fan recipe (openblade-domain fan_recipe) replays each row.
public sealed partial class ProductionBatteryPortTests
{
    private const string NativeFanRecipeVectors = "fan-recipe-vectors.json";
    private const string RegenerateNativeFanRecipeVectors = "OPENBLADE_REGENERATE_NATIVE_FAN_RECIPE_VECTORS";
    private const string NativeFanRecipeComment =
        "Recorded by ProductionBatteryPortTests.NativeFanRecipeVectors; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_FAN_RECIPE_VECTORS set to this directory. Each row starts at a 0D/82 "
        + "selector and manual flag on a power source (0 full, 1 battery, 2 limited, 3 unclassified external, "
        + "Windows and 07/8C agreeing) and requests fan mode 0 (Automatic), 1 (Fixed at 3700 RPM) or 3 (Maximum). "
        + "writes lists the submitted 0D/02 and 0D/01 setters as command and payload; refused is the managed "
        + "refusal, or null. changes rows also move both power readings to the second source after the first "
        + "setter; continued is whether every setter was still submitted. rereads rows return manual fans to "
        + "Automatic under a battery selector on source 3, where firmware keeps one manual flag for both fans "
        + "(shared) or one each; both channels read toSelector and toManual from the reread before the setter "
        + "after before setters (null for no change). writes counts the submitted setters and stopped is the "
        + "managed submission state of a stopped return, or null.";

    [Fact]
    public async Task NativeFanRecipeVectors_MatchThisPort()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeFanRecipeVectors);
        var recipes = new JsonArray();
        var changes = new JsonArray();
        foreach (byte selector in new byte[] { 0, 2, 3, 4, 5, 6 })
        {
            foreach (byte manual in new byte[] { 0, 1 })
            {
                foreach (FanMode mode in new[] { FanMode.Automatic, FanMode.Fixed, FanMode.Maximum })
                {
                    for (int source = 0; source < 4; source++)
                    {
                        (string[] writes, string? refused) = await RunFanRecipeAsync(selector, manual, mode, source, source);
                        recipes.Add(new JsonObject
                        {
                            ["selector"] = selector,
                            ["manual"] = manual,
                            ["mode"] = (int)mode,
                            ["source"] = source,
                            ["writes"] = new JsonArray([.. writes.Select(write => (JsonNode?)write)]),
                            ["refused"] = refused,
                        });
                        for (int next = 0; next < 4 && mode != FanMode.Maximum && writes.Length > 1; next++)
                        {
                            if (next == source) { continue; }
                            (string[] submitted, string? stopped) = await RunFanRecipeAsync(selector, manual, mode, source, next);
                            Assert.Equal(stopped is null, submitted.Length == writes.Length);
                            Assert.True(stopped is null || submitted.Length == 1);
                            changes.Add(new JsonObject
                            {
                                ["selector"] = selector,
                                ["manual"] = manual,
                                ["mode"] = (int)mode,
                                ["from"] = source,
                                ["to"] = next,
                                ["continued"] = stopped is null,
                            });
                        }
                    }
                }
            }
        }

        JsonArray rereads = await FanRereadsAsync();
        var root = new JsonObject
        {
            ["comment"] = NativeFanRecipeComment,
            ["recipes"] = recipes,
            ["changes"] = changes,
            ["rereads"] = rereads,
        };
        if (!string.IsNullOrEmpty(output))
        {
            // One row per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":").Append(root["comment"]!.ToJsonString());
            foreach (string section in new[] { "recipes", "changes", "rereads" })
            {
                text.Append(",\n\"").Append(section).Append("\":[\n")
                    .AppendJoin(",\n", root[section]!.AsArray().Select(row => row!.ToJsonString()))
                    .Append("\n]");
            }

            File.WriteAllText(Path.Combine(output, NativeFanRecipeVectors), text.Append("\n}\n").ToString(),
                new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }

        JsonNode recorded = JsonNode.Parse(File.ReadAllText(Path.Combine(AppContext.BaseDirectory, NativeFanRecipeVectors)))!;
        foreach (string section in new[] { "comment", "recipes", "changes", "rereads" })
        {
            Assert.True(JsonNode.DeepEquals(recorded[section], root[section]), $"{section} no longer matches this port.");
        }
    }

    private static async Task<JsonArray> FanRereadsAsync()
    {
        var rows = new JsonArray();
        foreach (byte selector in new byte[] { 3, 6 })
        {
            foreach (bool shared in new[] { false, true })
            {
                await AddAsync(null, selector, 1);
                foreach (int before in new[] { 0, 1 })
                {
                    foreach (byte toSelector in new byte[] { 0, 2, 3, 6 })
                    {
                        await AddAsync(before, toSelector, 0);
                        await AddAsync(before, toSelector, 1);
                    }
                }

                async Task AddAsync(int? before, byte toSelector, byte toManual)
                {
                    (int writes, WriteSubmissionState? stopped) =
                        await RunFanRereadAsync(selector, shared, before, toSelector, toManual);
                    rows.Add(new JsonObject
                    {
                        ["selector"] = selector,
                        ["shared"] = shared,
                        ["before"] = before,
                        ["toSelector"] = toSelector,
                        ["toManual"] = toManual,
                        ["writes"] = writes,
                        ["stopped"] = stopped?.ToString(),
                    });
                }
            }
        }

        return rows;
    }

    private static async Task<(int Writes, WriteSubmissionState? Stopped)> RunFanRereadAsync(
        byte selector, bool shared, int? before, byte toSelector, byte toManual)
    {
        var session = new OrdinaryAcSession { Mode = selector, Manual = 1, SharedManualFlag = shared };
        bool changed = false;
        session.BeforeSubmission = command =>
        {
            // The first two 0D/82 getters are the baseline.
            if (!changed && command.CommandId == 0x82 && session.Writes.Count() == before
                && session.Commands.Count(previous => previous.CommandId == 0x82) >= 2)
            {
                (session.Mode, session.Manual, changed) = (toSelector, toManual, true);
            }
        };
        await using var port = OrdinaryAcPort(session, () => PowerSource.ExternalUnknown, minimum: 2000);
        WriteSubmissionState? stopped = null;
        try
        {
            await port.SetFanControlAsync(new FanControlSettings(FanMode.Automatic, 3700, ManualFanCurve.Default), default);
        }
        catch (BladeWriteException exception)
        {
            stopped = exception.SubmissionState;
        }

        Assert.Equal(before is not null, changed);
        return (session.Writes.Count(), stopped);
    }

    private static async Task<(string[] Writes, string? Refused)> RunFanRecipeAsync(
        byte selector, byte manual, FanMode mode, int first, int next)
    {
        // Medium and Medium: restorable Custom levels, read back after a Custom transition.
        var session = new OrdinaryAcSession { Mode = selector, Manual = manual, Cpu = 1, Gpu = 1 };
        HidSessionResult<ReadOnlyMemory<byte>> unclassified = session.AdapterResult;
        int Source() => session.Writes.Any() ? next : first;
        session.BeforeSubmission = _ => session.AdapterResult = Source() switch
        {
            0 => Success([0x11, 0x11]),
            1 => Success([0x00, 0x11]),
            2 => Success([0x07, 0x11]),
            _ => unclassified,
        };
        await using var port = OrdinaryAcPort(session, () => Source() switch
        {
            0 => PowerSource.PluggedIn,
            1 => PowerSource.Battery,
            2 => PowerSource.UsbC,
            _ => PowerSource.ExternalUnknown,
        }, minimum: 2000);
        string? refused = null;
        try
        {
            await port.SetFanControlAsync(new FanControlSettings(mode, 3700, ManualFanCurve.Default), default);
        }
        catch (BladeWriteException exception)
        {
            refused = exception.Message;
        }

        return ([.. session.Writes.Select(command =>
            $"{command.ClassId:X2}{command.CommandId:X2}{Convert.ToHexString(command.Arguments.Span)}")], refused);
    }
}
