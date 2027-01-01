using System.Globalization;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

internal sealed record TraceResult(string Outcome, TraceBody Body)
{
    /// <summary>An outcome without I/O, or one that already summarizes several runs.</summary>
    internal static TraceResult Summary(string outcome, params string[] lines) => new(outcome, new(lines, null, 0));
}

/// <summary>
/// Renders one area. Models whose outcome and trace agree share one entry, and an already printed trace is
/// named by its content hash instead of being copied. See docs/windows-backend-replay.md for the format.
/// </summary>
internal sealed class TraceArea(string name)
{
    internal const string Header = "openblade-model-command-traces 1";
    private readonly List<string> order = [];
    private readonly Dictionary<string, List<(string Model, TraceResult Result)>> cases = new(StringComparer.Ordinal);

    internal string Name { get; } = name;

    internal void Add(string caseName, ExperimentalBladeModel model, TraceResult result)
    {
        if (!cases.TryGetValue(caseName, out List<(string, TraceResult)>? entries))
        {
            cases.Add(caseName, entries = []);
            order.Add(caseName);
        }
        entries.Add((model.ProductId.ToString("X4", CultureInfo.InvariantCulture), result));
    }

    internal string Render()
    {
        var text = new StringBuilder();
        text.Append(Header).Append('\n').Append("area ").Append(Name).Append('\n');
        var printed = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (string caseName in order)
        {
            text.Append('\n').Append("case ").Append(caseName).Append('\n');
            foreach (IGrouping<(string, string), (string Model, TraceResult Result)> group in cases[caseName]
                .GroupBy(entry => (Label(entry.Result), Body(entry.Result))))
            {
                (string outcome, string body) = group.Key;
                text.Append("for ").AppendJoin(' ', group.Select(entry => entry.Model)).Append(" = ").Append(outcome);
                if (body.Length == 0)
                {
                    text.Append('\n');
                    continue;
                }
                string hash = Hash(body);
                text.Append(" #").Append(hash).Append('\n');
                if (printed.TryAdd(hash, body))
                {
                    text.Append(body);
                }
                else
                {
                    Assert.Equal(printed[hash], body);
                }
            }
        }
        return text.ToString();
    }

    internal static string Hash(string body) =>
        Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(body)))[..10].ToLowerInvariant();

    // A session's first ID depends on the optional reads at its open, so it belongs to the entry, not to the shared trace.
    private static string Label(TraceResult result) =>
        result.Outcome + (result.Body.FirstTransaction is { } id ? $" @{id:X2}" : string.Empty);

    private static string Body(TraceResult result) => string.Concat(result.Body.Lines.Select(static line => $"  {line}\n"));
}

/// <summary>The reader side of the format. The lint test uses it, and a native consumer can mirror it.</summary>
internal static partial class TraceFixture
{
    internal sealed record Entry(string Case, IReadOnlyList<string> Models, string Outcome, byte? FirstTransaction, IReadOnlyList<string> Lines)
    {
        internal bool HasSetter => Lines.Any(static line => SetterLine().IsMatch(line));
    }

    internal static (string Area, IReadOnlyList<Entry> Entries) Parse(string text)
    {
        Assert.DoesNotContain('\r', text);
        Assert.EndsWith("\n", text, StringComparison.Ordinal);
        string[] lines = text[..^1].Split('\n');
        Assert.Equal(TraceArea.Header, lines[0]);
        Assert.StartsWith("area ", lines[1], StringComparison.Ordinal);
        var entries = new List<Entry>();
        var bodies = new Dictionary<string, string[]>(StringComparer.Ordinal);
        string currentCase = string.Empty;
        for (int index = 2; index < lines.Length;)
        {
            string line = lines[index++];
            if (line.Length == 0)
            {
                Assert.StartsWith("case ", lines[index], StringComparison.Ordinal);
                currentCase = lines[index++][5..];
                Assert.StartsWith("for ", lines[index], StringComparison.Ordinal);
                continue;
            }
            Match match = EntryLine().Match(line);
            Assert.True(match.Success, $"Unknown entry line: {line}");
            int start = index;
            while (index < lines.Length && lines[index].StartsWith("  ", StringComparison.Ordinal))
            {
                index++;
            }
            string[] body = [.. lines[start..index].Select(static item => item[2..])];
            string hash = match.Groups["hash"].Value;
            if (hash.Length > 0 && body.Length > 0)
            {
                Assert.Equal(TraceArea.Hash(string.Concat(body.Select(static item => $"  {item}\n"))), hash);
                Assert.True(bodies.TryAdd(hash, body), $"Trace {hash} is printed twice.");
            }
            else if (hash.Length > 0)
            {
                Assert.True(bodies.TryGetValue(hash, out string[]? shared), $"Trace {hash} is named before it is printed.");
                body = shared!;
            }
            else
            {
                Assert.Empty(body);
            }
            foreach (string item in body)
            {
                Assert.True(TraceLine().IsMatch(item), $"Unknown trace line: {item}");
            }
            byte? first = match.Groups["first"] is { Success: true } id
                ? byte.Parse(id.Value, NumberStyles.HexNumber, CultureInfo.InvariantCulture) : null;
            // The entry names the ID of the first request that prints none.
            Assert.Equal(body.Any(static item => ImplicitIdLine().IsMatch(item)), first.HasValue);
            entries.Add(new(currentCase, match.Groups["models"].Value.Split(' '), match.Groups["outcome"].Value, first, body));
        }
        return (lines[1][5..], entries);
    }

    [GeneratedRegex(@"^for (?<models>[0-9A-F]{4}( [0-9A-F]{4})*) = (?<outcome>[^#@]*[^#@ ])( @(?<first>[0-9A-F]{2}))?( #(?<hash>[0-9a-f]{10}))?$", RegexOptions.CultureInvariant)]
    private static partial Regex EntryLine();

    [GeneratedRegex(@"^((c\d )?[GS](@[0-9A-F]{2})? [0-9A-F]{2}/[0-9A-F]{2} [0-9A-F]*( [0-9A-F]{6}(\*\d+)?)* > (=|-|\.|lost|refused|![0-9A-F]{2}|[0-9A-F]+)"
        + @"|c\d (open (operational|metadata)( denied)?|close|release)|wait \d+ms|time \+\d+ms|do .+|got .+|journal .+"
        + @"|([0-9A-F]{2}|not-supported) from \d+ (last \d+|continues) .+)$", RegexOptions.CultureInvariant)]
    private static partial Regex TraceLine();

    [GeneratedRegex(@"^(c\d )?[GS] ", RegexOptions.CultureInvariant)]
    private static partial Regex ImplicitIdLine();

    // A frame setter has a fixed vendor ID, printed as S@FF.
    [GeneratedRegex(@"^(c\d )?S[@ ]", RegexOptions.CultureInvariant)]
    private static partial Regex SetterLine();
}

internal static class TraceText
{
    internal static string Bytes(ReadOnlySpan<byte> value) => Convert.ToHexString(value);

    /// <summary>A matrix row prints its four address bytes and then run-length encoded RGB triples.</summary>
    internal static string Payload(TraceRequest request)
    {
        byte[] a = request.Arguments;
        if (!request.Is(0x03, 0x0B))
        {
            return Bytes(a);
        }
        Assert.Equal(1, a.Length % 3);
        var text = new StringBuilder(Bytes(a.AsSpan(0, 4)));
        for (int offset = 4; offset < a.Length;)
        {
            string color = Bytes(a.AsSpan(offset, 3));
            int count = 1;
            while (offset + count * 3 < a.Length && Bytes(a.AsSpan(offset + count * 3, 3)) == color)
            {
                count++;
            }
            text.Append(' ').Append(color);
            if (count > 1)
            {
                text.Append('*').Append(count);
            }
            offset += count * 3;
        }
        return text.ToString();
    }

    internal static string Of(ProductionPerformanceFanState state) =>
        Thermal(state.Performance, state.Fans, state.HyperBoostActive, state.CustomPerformance);

    private static string Thermal(PerformancePreset? performance, FanMode? fans, bool? hyperBoost, CustomPerformanceSettings? custom) =>
        $"{(hyperBoost == true ? "HyperBoost+" : "")}{performance?.ToString() ?? "unknown"}/{fans?.ToString() ?? "unknown"}"
        + (hyperBoost is null ? " hyperboost=unknown" : string.Empty)
        + (custom is null ? string.Empty : $" {Of(custom)}");

    internal static string Of(CustomPerformanceSettings value) =>
        $"cpu={value.Cpu} gpu={value.Gpu}{(value.MaximumFans ? " maximum-fans" : "")}";

    internal static string Of(ConfirmedBatteryState state) =>
        $"limit={(state.ProtectionEnabled ? state.ChargeLimitPercent!.Value.ToString(CultureInfo.InvariantCulture) : "off")}"
        + (state.TemporaryFullCharge is { } active ? $" full-charge={(active ? "on" : "off")}" : string.Empty);

    internal static string Of(bool? value) => value switch { true => "on", false => "off", null => "unknown" };

    internal static string Of(LightingSettings? value) => value is null ? "unknown" : value.Parameters switch
    {
        StaticLightingParameters p => $"Static {Of(p.Color)}",
        BreathingLightingParameters p => $"Breathing {p.ColorMode}{Optional(p.PrimaryColor)}{Optional(p.SecondaryColor)}",
        WaveLightingParameters p => $"Wave {p.Direction}",
        _ => value.Effect.ToString(),
    } + $" {value.Brightness}%";

    internal static string Of(IndependentLightingSettings? value) => value is null ? "unknown"
        : $"brightness={value.Brightness?.ToString(CultureInfo.InvariantCulture) ?? "unknown"} logo={value.LogoMode?.ToString() ?? "unknown"}"
            + (value.VaporChamberLightingEnabled is { } vapor ? $" vapor-chamber={Of(vapor)}" : "")
            + (value.TouchpadStatusIndicatorEnabled is { } touchpad ? $" touchpad={Of(touchpad)}" : "");

    internal static string Of(ConfirmedDeviceState state) =>
        Thermal(state.Performance, state.Fans, state.HyperBoostActive, state.CustomPerformance)
        + (state.Battery is { } battery ? $" {Of(battery)}" : "")
        + (state.Lighting is { } lighting ? $" lighting={Of(lighting)}" : "")
        + (state.LogoLighting is { } logo ? $" logo={logo}" : "")
        + (state.IndependentLighting is { } independent ? $" independent[{Of(independent)}]" : "")
        + (state.LocalDimmingActive is { } dimming ? $" local-dimming={Of(dimming)}" : "");

    private static string Of(RgbColor color) => $"{color.Red:X2}{color.Green:X2}{color.Blue:X2}";

    private static string Optional(RgbColor? color) => color is { } value ? $" {Of(value)}" : string.Empty;

    /// <summary>Maps the typed result of one port call. Message wording is not part of the oracle.</summary>
    internal static async Task<string> OutcomeAsync(Func<Task<string?>> operation)
    {
        try
        {
            string? value = await operation();
            return string.IsNullOrEmpty(value) ? "ok" : $"ok {value}";
        }
        catch (CapabilityUnavailableException)
        {
            return "unavailable";
        }
        catch (BladeWriteException error)
        {
            string state = error.SubmissionState == WriteSubmissionState.Indeterminate ? "indeterminate" : "not-applied";
            string phase = error.FailurePhase == BladeWriteFailurePhase.Unspecified ? "" : $" phase={error.FailurePhase}";
            string cleared = error.MaximumFansClearedBeforeFailure ? " maximum-fans-cleared" : "";
            return $"{state}{Cause(error.InnerException)}{phase}{cleared}";
        }
        catch (DeviceStateContentRejectedException error)
        {
            return $"rejected {error.Query}";
        }
        catch (NativeDeviceReadException error)
        {
            return $"read-failed {error.Failure}/{error.Diagnostic?.Phase}/{error.Diagnostic?.ProtocolValidationFailure}".TrimEnd('/');
        }
        catch (RazerProtocolException error)
        {
            return $"protocol-failed {error.ValidationFailure}";
        }
        catch (OperationCanceledException)
        {
            return "canceled";
        }
        catch (IOException)
        {
            return "read-failed content";
        }
        catch (ArgumentException)
        {
            return "argument-invalid";
        }
    }

    // A refusal decided from confirmed state and a refusal caused by an unusable read differ.
    private static string Cause(Exception? inner) => inner switch
    {
        DeviceStateContentRejectedException error => $" cause=rejected-{error.Query}",
        NativeDeviceReadException error => $" cause=read-{error.Failure}",
        CapabilityUnavailableException => " cause=unavailable",
        BladeWriteException { InnerException: { } deeper } => Cause(deeper),
        RazerProtocolException error => $" cause=protocol-{error.ValidationFailure}",
        BladeWriteException or null => "",
        IOException => " cause=content",
        _ => $" cause={inner.GetType().Name}",
    };
}
