using System.Reflection;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// The native cooling pad's codec, settings, curves and state files are pinned against managed.
// Every expectation runs through the real managed classes: CoolingPadProtocol, CoolingPadSettings,
// CoolingPadAutoCurves, CoolingPadControlRuntime's curve target, KeyboardLightingFrameStream and
// CoolingPadStateStore over a real directory. openblade-protocol, openblade-domain and the host's
// cooling_pad module replay the same file. CoolingPadNativeRuntimeVectorsTests covers the runtime.
public sealed class CoolingPadNativeVectorsTests
{
    private const string VectorsFile = "cooling-pad-vectors.json";
    private const string RegenerateVariable = "OPENBLADE_REGENERATE_NATIVE_COOLING_PAD_VECTORS";
    private const string Owner = "S-1-5-21-1000000000-2000000000-3000000000-1001";

    private const string Comment =
        "Recorded by CoolingPadNativeVectorsTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_COOLING_PAD_VECTORS set to this directory. Payloads are hex. "
        + "A command row is one CoolingPadProtocol command with its arguments; a null payload is an "
        + "argument managed refuses. A reply row is whether that command's length and content rules "
        + "accept a payload, with managed's decoded value. A confirmation row is ConfirmsEffect. An "
        + "effect row is EffectFor. A strip row is KeyboardLightingFrameStream.Publish. A curve row is "
        + "CoolingPadControlRuntime.Evaluate from -5 to 115 C. An automatic row is "
        + "CoolingPadAutoCurves.Target. A target row is one CurveTargetAsync read of a named sequence: "
        + "the clock advances advanceMilliseconds first, reset clears the history before it, and null "
        + "is a missing reading. A document row is a file CoolingPadStateStore wrote. A load row is a "
        + "file text with whether CoolingPadStateStore loads it.";

    private static readonly JsonSerializerOptions Web = new(JsonSerializerDefaults.Web);
    private static readonly JsonSerializerOptions Plain = new() { Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };

    [Fact]
    public async Task NativeCoolingPadVectors_MatchManaged()
    {
        var sections = new JsonObject
        {
            ["commands"] = Commands(),
            ["replies"] = Replies(),
            ["confirmations"] = Confirmations(),
            ["brightness"] = Brightness(),
            ["effects"] = Effects(),
            ["strips"] = Strips(),
            ["settings"] = SettingsRows(),
            ["curves"] = Curves(),
            ["automatic"] = Automatic(),
            ["targets"] = await TargetsAsync(),
            ["documents"] = await DocumentsAsync(),
            ["loads"] = await LoadsAsync(),
        };
        CompareOrRecord(VectorsFile, RegenerateVariable, Comment, sections);
    }

    internal static void CompareOrRecord(string file, string variable, string comment, JsonObject sections)
    {
        string? output = Environment.GetEnvironmentVariable(variable);
        if (!string.IsNullOrEmpty(output))
        {
            // One row per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":").Append(JsonValue.Create(comment).ToJsonString(Plain));
            foreach ((string name, JsonNode? rows) in sections)
            {
                text.Append(",\n\"").Append(name).Append("\":[\n")
                    .AppendJoin(",\n", rows!.AsArray().Select(row => row!.ToJsonString(Plain))).Append("\n]");
            }
            File.WriteAllText(Path.Combine(output, file), text.Append("\n}\n").ToString(), new UTF8Encoding(false));
            return;
        }
        JsonObject recorded = JsonNode.Parse(File.ReadAllText(Path.Combine(AppContext.BaseDirectory, file)))!.AsObject();
        Assert.Equal(["comment", .. sections.Select(section => section.Key)], recorded.Select(member => member.Key));
        Assert.Equal(comment, recorded["comment"]!.GetValue<string>());
        foreach ((string name, JsonNode? rows) in sections)
        {
            JsonArray expected = recorded[name]!.AsArray(), actual = rows!.AsArray();
            Assert.Equal(expected.Count, actual.Count);
            for (int i = 0; i < actual.Count; i++)
            { Assert.Equal(expected[i]!.ToJsonString(Plain), actual[i]!.ToJsonString(Plain)); }
        }
    }

    private static string Hex(ReadOnlySpan<byte> bytes) => Convert.ToHexString(bytes);
    private static CoolingPadColor Rgb(byte r, byte g, byte b) => new(r, g, b);
    private static JsonArray Colors(IEnumerable<CoolingPadColor> colors) =>
        new(colors.Select(color => (JsonNode)Hex([color.R, color.G, color.B])!).ToArray());

    private static JsonObject Effect(CoolingPadLightingConfiguration effect) => new()
    {
        ["profile"] = effect.Profile,
        ["effect"] = effect.Effect,
        ["flags"] = effect.Flags,
        ["rate"] = effect.Rate,
        ["colors"] = Colors(effect.Colors),
    };

    private static JsonArray Commands()
    {
        var rows = new JsonArray();
        void Add(string name, JsonArray arguments, Func<RazerCommandSpec> create)
        {
            RazerCommandSpec? command;
            try { command = create(); }
            catch (ArgumentException) { command = null; }
            rows.Add(new JsonObject
            {
                ["command"] = name,
                ["arguments"] = arguments,
                ["code"] = command is { } known ? $"{known.ClassId:X2}/{known.CommandId:X2}" : null,
                ["payload"] = command is { } spec ? Hex(spec.Arguments.Span) : null,
            });
        }
        foreach (CoolingPadFanOwnership owner in Enum.GetValues<CoolingPadFanOwnership>())
        { Add("fanQuery", [(int)owner], () => CoolingPadProtocol.FanQuery(owner)); }
        Add("targetQuery", [], CoolingPadProtocol.TargetQuery);
        Add("deviceModeQuery", [], CoolingPadProtocol.DeviceModeQuery);
        Add("regionQuery", [], CoolingPadProtocol.RegionQuery);
        Add("brightnessQuery", [5], () => CoolingPadProtocol.BrightnessQuery(5));
        foreach (byte profile in (byte[])[0, 1]) { Add("effectQuery", [profile], () => CoolingPadProtocol.EffectQuery(profile)); }
        foreach (CoolingPadFanOwnership owner in Enum.GetValues<CoolingPadFanOwnership>())
        {
            foreach (CoolingPadFanPreset preset in Enum.GetValues<CoolingPadFanPreset>())
            {
                foreach (int rpm in (int[])[0, 450, 500, 1525, 3200, 3250])
                { Add("fanSet", [(int)owner, (int)preset, rpm], () => CoolingPadProtocol.FanSet(new(owner, preset, rpm))); }
            }
        }
        foreach (int rpm in (int[])[-50, 0, 450, 500, 549, 550, 3200, 3250])
        { Add("demandSet", [rpm], () => CoolingPadProtocol.DemandSet(rpm)); }
        foreach (CoolingPadDeviceMode mode in Enum.GetValues<CoolingPadDeviceMode>())
        { Add("deviceModeSet", [(int)mode], () => CoolingPadProtocol.DeviceModeSet(mode)); }
        foreach (byte raw in (byte[])[0, 127, 255]) { Add("brightnessSet", [raw], () => CoolingPadProtocol.BrightnessSet(raw)); }
        foreach (CoolingPadLightingConfiguration effect in Configurations())
        { Add("effectSet", [Effect(effect)], () => CoolingPadProtocol.EffectSet(effect)); }
        CoolingPadColor[] frame = [.. Enumerable.Range(0, 18).Select(i => Rgb((byte)i, (byte)(100 + i), (byte)(255 - i)))];
        Add("frameSet", Colors(frame), () => CoolingPadProtocol.FrameSet(frame));
        return rows;
    }

    private static IEnumerable<CoolingPadLightingConfiguration> Configurations() =>
    [
        new(1, 0, 0, 0, 0, []),
        new(1, 0, 1, 0, 0, [Rgb(1, 2, 3)]),
        new(0, 0, 2, 7, 9, [Rgb(1, 2, 3), Rgb(4, 5, 6)]),
        new(1, 0, 4, 2, 40, []),
        new(0, 0, 8, 0, 0, []),
    ];

    private static JsonArray Replies()
    {
        var rows = new JsonArray();
        void Add(string name, int? argument, RazerCommandSpec command, byte[] payload, JsonNode? decoded)
        {
            bool accepted = (command.AllowVariableResponseLength || payload.Length == command.ExpectedPayloadLength)
                && command.PayloadValidator!(payload);
            rows.Add(new JsonObject
            {
                ["command"] = name,
                ["argument"] = argument,
                ["payload"] = Hex(payload),
                ["accepted"] = accepted,
                ["decoded"] = accepted ? decoded : null,
            });
        }
        foreach (byte owner in (byte[])[0, 1])
        {
            foreach (byte[] payload in (byte[][])[[0], [0, 0], [0, 1, 30], [1, 1, 30], [1, 2, 64], [1, 2, 65], [0, 3], [0, 3, 0],
                [0, 6], [1, 6], [0, 7], [0, 0, 10, 0], []])
            {
                JsonNode? decoded = CoolingPadProtocol.TryDecodeFan(payload, (CoolingPadFanOwnership)owner, out var fan)
                    ? new JsonArray((int)fan!.Ownership, (int)fan.Preset, fan.ConfiguredRpm) : null;
                Add("fanQuery", owner, CoolingPadProtocol.FanQuery((CoolingPadFanOwnership)owner), payload, decoded);
            }
        }
        foreach (byte[] payload in (byte[][])[[1, 5, 0], [1, 5, 64], [1, 5, 65], [1, 4, 10], [0, 5, 10], [1, 5]])
        { Add("targetQuery", null, CoolingPadProtocol.TargetQuery(), payload, payload.Length == 3 ? CoolingPadProtocol.DecodeTarget(payload[2]) : null); }
        foreach (byte[] payload in (byte[][])[[0, 0], [3, 0], [1, 0], [3, 1], [3], [3, 0, 0]])
        { Add("deviceModeQuery", null, CoolingPadProtocol.DeviceModeQuery(), payload, payload[0]); }
        foreach (byte[] payload in (byte[][])[[5, 25, 3, 1, 18], [5, 25, 3, 2, 18], [5, 25, 3, 1, 17], [5, 25, 3, 1],
            [7, 0, 0, 1, 18, 9, 9, 9, 9, 9], [7, 0, 0, 1, 18, 9], [.. new byte[] { 2, 0, 0, 1, 18 }, .. new byte[75]]])
        {
            JsonNode? decoded = CoolingPadProtocol.TryDecodeRegion(payload, out byte region) ? region : null;
            Add("regionQuery", null, CoolingPadProtocol.RegionQuery(), payload, decoded);
        }
        foreach (byte[] payload in (byte[][])[[1, 5, 200], [1, 0, 200], [0, 5, 200], [1, 5]])
        { Add("brightnessQuery", 5, CoolingPadProtocol.BrightnessQuery(5), payload, payload.Length == 3 ? payload[2] : null); }
        foreach (byte profile in (byte[])[0, 1])
        {
            for (byte effect = 0; effect <= 10; effect++)
            {
                foreach (byte count in (byte[])[0, 1, 2, 3])
                {
                    byte[] payload = [0, 5, effect, 2, 40, count, 1, 2, 3, 4, 5, 6];
                    JsonNode? decoded = CoolingPadProtocol.TryDecodeEffect(payload, profile, out var light) ? Effect(light!) : null;
                    Add("effectQuery", profile, CoolingPadProtocol.EffectQuery(profile), payload, decoded);
                }
            }
            foreach (byte[] payload in (byte[][])[[1, 5, 1, 0, 0, 1, 1, 2, 3, 0, 0, 0], [0, 5, 1, 0, 0, 1, 1, 2, 3, 0, 0], [0, 5, 7, 0, 0, 0]])
            { Add("effectQuery", profile, CoolingPadProtocol.EffectQuery(profile), payload, null); }
        }
        foreach (byte[] payload in (byte[][])[[], [1, 5, 30], [1, 5, 31], [1, 5]])
        { Add("demandSet", 1500, CoolingPadProtocol.DemandSet(1500), payload, null); }
        return rows;
    }

    private static JsonArray Confirmations()
    {
        CoolingPadLightingConfiguration[] values =
        [
            new(1, 0, 1, 0, 0, [Rgb(1, 2, 3)]), new(1, 0, 1, 0, 0, [Rgb(9, 2, 3)]), new(0, 0, 1, 0, 0, [Rgb(1, 2, 3)]),
            new(1, 0, 1, 1, 0, [Rgb(1, 2, 3)]), new(1, 0, 1, 0, 1, [Rgb(1, 2, 3)]), new(1, 0, 1, 0, 0, []),
            new(1, 0, 2, 0, 0, [Rgb(1, 2, 3)]), new(1, 0, 2, 0, 0, [Rgb(9, 2, 3)]),
            new(1, 0, 2, 0, 0, [Rgb(1, 2, 3), Rgb(4, 5, 6)]), new(1, 0, 2, 0, 0, [Rgb(9, 2, 3), Rgb(4, 5, 6)]),
            new(1, 0, 2, 0, 0, [Rgb(1, 2, 3), Rgb(4, 5, 7)]), new(0, 0, 8, 0, 0, []), new(0, 0, 8, 1, 2, [Rgb(1, 2, 3)]),
        ];
        var rows = new JsonArray();
        foreach (CoolingPadLightingConfiguration requested in values)
        {
            foreach (CoolingPadLightingConfiguration readback in values)
            {
                rows.Add(new JsonObject
                {
                    ["requested"] = Effect(requested),
                    ["readback"] = Effect(readback),
                    ["confirmed"] = CoolingPadProtocol.ConfirmsEffect(requested, readback),
                });
            }
        }
        return rows;
    }

    private static JsonArray Brightness() =>
    [
        new JsonObject { ["percentToRaw"] = new JsonArray(Enumerable.Range(0, 101).Select(percent => (JsonNode)(int)CoolingPadProtocol.PercentToRaw(percent)).ToArray()) },
        new JsonObject { ["rawToPercent"] = new JsonArray(Enumerable.Range(0, 256).Select(raw => (JsonNode)CoolingPadProtocol.RawToPercent((byte)raw)).ToArray()) },
    ];

    private static JsonArray Effects()
    {
        var rows = new JsonArray();
        foreach (CoolingPadLightingMode mode in Enum.GetValues<CoolingPadLightingMode>())
        {
            if (mode == CoolingPadLightingMode.Keep) { continue; }
            foreach (CoolingPadColor? second in (CoolingPadColor?[])[null, Rgb(4, 5, 6)])
            {
                foreach (CoolingPadWaveDirection direction in Enum.GetValues<CoolingPadWaveDirection>())
                {
                    var settings = new CoolingPadSettings { LightingMode = mode, Color = Rgb(1, 2, 3), SecondaryColor = second, WaveDirection = direction };
                    rows.Add(new JsonObject
                    {
                        ["settings"] = JsonSerializer.SerializeToNode(settings, Web),
                        ["effect"] = Effect(CoolingPadProtocol.EffectFor(settings)),
                    });
                }
            }
        }
        return rows;
    }

    private static JsonArray Strips()
    {
        object sync = typeof(KeyboardLightingFrameStream).GetField("Sync", BindingFlags.Static | BindingFlags.NonPublic)!.GetValue(null)!;
        var rows = new JsonArray();
        foreach ((int columns, int height, int count) in ((int, int, int)[])[(17, 6, 102), (16, 6, 96), (1, 1, 1), (40, 2, 80), (17, 6, 101), (0, 6, 0)])
        {
            RgbColor[] frame = [.. Enumerable.Range(0, count).Select(i => new RgbColor((byte)(i * 37), (byte)(255 - i), (byte)(i * i)))];
            object owner = new();
            CoolingPadMirrorFrame? latest;
            bool published;
            // Other tests publish frames too; the stream's own lock keeps this read to this frame.
            lock (sync)
            {
                long? before = KeyboardLightingFrameStream.Latest?.Sequence;
                KeyboardLightingFrameStream.Publish(frame, columns, height, owner);
                latest = KeyboardLightingFrameStream.Latest;
                published = latest is not null && latest.Sequence != before;
            }
            rows.Add(new JsonObject
            {
                ["columns"] = columns,
                ["rows"] = height,
                ["frame"] = Hex([.. frame.SelectMany(color => (byte[])[color.Red, color.Green, color.Blue])]),
                ["strip"] = published ? Colors(latest!.Colors) : null,
            });
            KeyboardLightingFrameStream.Clear(owner);
        }
        return rows;
    }

    private static JsonArray SettingsRows()
    {
        CoolingPadSettings standard = new();
        CoolingPadCurvePoint[] sixteen = [.. Enumerable.Range(0, 16).Select(i => new CoolingPadCurvePoint(i * 5, 500 + i * 50))];
        CoolingPadSettings[] values =
        [
            standard,
            standard with { FixedRpm = 450 }, standard with { FixedRpm = 500 }, standard with { FixedRpm = 3200 },
            standard with { FixedRpm = 3250 }, standard with { FixedRpm = 1525 },
            standard with { BrightnessPercent = -1 }, standard with { BrightnessPercent = 0 }, standard with { BrightnessPercent = 101 },
            standard with { FanMode = (CoolingPadFanMode)5 }, standard with { LightingMode = (CoolingPadLightingMode)7 },
            standard with { TemperatureSource = (CoolingPadTemperatureSource)3 }, standard with { AutoProfile = (CoolingPadAutoProfile)3 },
            standard with { WaveDirection = 0 }, standard with { WaveDirection = CoolingPadWaveDirection.Left },
            standard with { CpuCurve = [new(40, 500)] }, standard with { GpuCurve = [] },
            standard with { CpuCurve = sixteen }, standard with { CpuCurve = [.. sixteen, new(110, 3200)] },
            standard with { CpuCurve = [new(40, 500), new(40, 600)] }, standard with { CpuCurve = [new(40, 600), new(50, 500)] },
            standard with { CpuCurve = [new(40, 600), new(50, 600)] }, standard with { CpuCurve = [new(-1, 500), new(50, 600)] },
            standard with { CpuCurve = [new(0, 500), new(110, 600)] }, standard with { CpuCurve = [new(0, 500), new(111, 600)] },
            standard with { GpuCurve = [new(40, 500), new(50, 525)] },
            standard with { SecondaryColor = Rgb(1, 2, 3) },
        ];
        return new(values.Select(value => (JsonNode)new JsonObject
        {
            ["settings"] = JsonSerializer.SerializeToNode(value, Web),
            ["wellFormed"] = CoolingPadSettings.IsWellFormed(value),
        }).ToArray());
    }

    private static JsonArray Points(IReadOnlyList<CoolingPadCurvePoint> points) =>
        new(points.Select(point => (JsonNode)new JsonArray(point.TemperatureCelsius, point.Rpm)).ToArray());

    private static JsonArray Curves()
    {
        var curves = new List<(string? Table, int? Profile, IReadOnlyList<CoolingPadCurvePoint> Points)>
        {
            (null, null, CoolingPadSettings.Default.CpuCurve),
            // Spans of 8 and 3 C put exact halves into the interpolated step.
            (null, null, [new(40, 500), new(48, 600), new(51, 850), new(59, 1000), new(62, 3200)]),
            (null, null, [new(0, 500), new(110, 3200)]),
        };
        foreach (CoolingPadAutoProfile profile in Enum.GetValues<CoolingPadAutoProfile>())
        {
            curves.Add(("cpu", (int)profile, CoolingPadAutoCurves.Cpu(profile)));
            curves.Add(("gpu", (int)profile, CoolingPadAutoCurves.Gpu(profile)));
        }
        return new(curves.Select(curve => (JsonNode)new JsonObject
        {
            ["table"] = curve.Table,
            ["profile"] = curve.Profile,
            ["points"] = Points(curve.Points),
            ["speeds"] = new JsonArray(Enumerable.Range(-5, 121)
                .Select(temperature => (JsonNode)CoolingPadControlRuntime.Evaluate(curve.Points, temperature)).ToArray()),
        }).ToArray());
    }

    private static JsonArray Automatic()
    {
        var rows = new JsonArray();
        foreach (CoolingPadAutoProfile profile in Enum.GetValues<CoolingPadAutoProfile>())
        {
            foreach (CoolingPadTemperatureSource source in Enum.GetValues<CoolingPadTemperatureSource>())
            {
                foreach ((int cpu, int? gpu) in ((int, int?)[])[(35, 35), (62, 48), (48, 62), (88, null), (30, null)])
                {
                    rows.Add(new JsonObject
                    {
                        ["profile"] = (int)profile,
                        ["preset"] = (int)CoolingPadAutoCurves.Preset(profile),
                        ["source"] = (int)source,
                        ["cpu"] = cpu,
                        ["gpu"] = gpu,
                        ["target"] = CoolingPadAutoCurves.Target(profile, source, cpu, gpu),
                    });
                }
            }
        }
        return rows;
    }

    private sealed class Clock : TimeProvider
    {
        internal DateTimeOffset Now = DateTimeOffset.UnixEpoch;
        public override DateTimeOffset GetUtcNow() => Now;
        public override long GetTimestamp() => Now.UtcTicks;
        public override long TimestampFrequency => TimeSpan.TicksPerSecond;
    }

    private sealed class Temperatures : IFanTemperatureSource
    {
        internal FanTemperatureReadings Reading;
        public ValueTask<FanTemperatureReadings> ReadAsync(CancellationToken token) => throw new NotSupportedException();
        public ValueTask<FanTemperatureReadings> ReadForFanCurveAsync(bool includeCpu, bool includeGpu, CancellationToken token) =>
            ValueTask.FromResult(Reading);
    }

    private sealed class NoProvider : ICoolingPadDeviceProvider
    {
        public Task<ICoolingPadDevice?> OpenAsync(CancellationToken cancellationToken) => throw new NotSupportedException();
    }

    private static async Task<JsonArray> TargetsAsync()
    {
        var rows = new JsonArray();
        CoolingPadSettings curve = new() { FanMode = CoolingPadFanMode.HostCurve };
        CoolingPadSettings auto = new() { FanMode = CoolingPadFanMode.Auto };
        (string Name, CoolingPadSettings Settings, (int Advance, bool Reset, FanTemperatureReadings Reading)[] Steps)[] sequences =
        [
            ("both-curve", curve,
            [
                (0, false, new(65, 60)), (1000, false, new(75, 60)), (1000, false, new(75, 60)), (1000, false, new(60, 60)),
                (1000, false, new(60, 72)), (5000, false, new(60, 72)), (1000, false, new(null, 72)), (1000, false, new(60, 72)),
                (1000, false, new(60, null)), (1000, false, new(60, null, true)), (1000, false, new(60, null, true, true)),
                (1000, false, new(116, 50)), (1000, false, new(-1, 50)), (1000, false, new(50, 50)), (11000, false, new(80, 50)),
                (0, true, new(55, 50)),
            ]),
            ("cpu-emergency", curve with { TemperatureSource = CoolingPadTemperatureSource.Cpu },
            [
                (0, false, new(50, null)), (1000, false, new(95, null)), (1000, false, new(96, null)), (999, false, new(95, null)),
                (1, false, new(95, null)), (1000, false, new(94, null)), (1000, false, new(92, null)), (1000, false, new(91, null)),
                (1000, false, new(95, null)), (1000, false, new(94, null)), (1000, false, new(95, null)), (2000, false, new(95, null)),
                (100, true, new(95, null)),
            ]),
            ("gpu-emergency", auto with { TemperatureSource = CoolingPadTemperatureSource.Gpu, AutoProfile = CoolingPadAutoProfile.Quiet },
            [
                (0, false, new(null, 87)), (2000, false, new(null, 87)), (1000, false, new(null, 84)), (1000, false, new(null, 83)),
                (1000, false, new(null, null, false, true)), (1000, false, new(null, 87)), (1000, false, new(null, 88)),
                (1000, false, new(null, null)),
            ]),
            ("both-auto", auto with { AutoProfile = CoolingPadAutoProfile.Performance },
            [
                (0, false, new(50, 40)), (1000, false, new(70, 40)), (1000, false, new(70, 65)), (1000, false, new(50, null, true, true)),
                (1000, false, new(40, 40)), (1000, false, new(40, 40)), (1000, false, new(95, 88)), (2000, false, new(94, 87)),
            ]),
            ("gpu-off-curve", curve with { TemperatureSource = CoolingPadTemperatureSource.Gpu, GpuCurve = [new(30, 700), new(60, 900)] },
                [(0, false, new(90, null, false, true)), (1000, false, new(90, 45)), (1000, false, new(90, null))]),
        ];
        MethodInfo target = typeof(CoolingPadControlRuntime).GetMethod("CurveTargetAsync", BindingFlags.Instance | BindingFlags.NonPublic)!;
        MethodInfo resetHistory = typeof(CoolingPadControlRuntime).GetMethod("ResetTemperatureHistory", BindingFlags.Instance | BindingFlags.NonPublic)!;
        foreach ((string name, CoolingPadSettings settings, var steps) in sequences)
        {
            var clock = new Clock();
            var temperatures = new Temperatures();
            var runtime = new CoolingPadControlRuntime(new NoProvider(), new CoolingPadStateStore(), temperatures, clock);
            foreach ((int advance, bool reset, FanTemperatureReadings reading) in steps)
            {
                clock.Now += TimeSpan.FromMilliseconds(advance);
                if (reset) { resetHistory.Invoke(runtime, null); }
                temperatures.Reading = reading;
                int? speed;
                try { speed = await (Task<int>)target.Invoke(runtime, [settings, CancellationToken.None])!; }
                catch (InvalidOperationException) { speed = null; }
                rows.Add(new JsonObject
                {
                    ["sequence"] = name,
                    ["settings"] = JsonSerializer.SerializeToNode(settings, Web),
                    ["advanceMilliseconds"] = advance,
                    ["reset"] = reset,
                    ["cpu"] = reading.CpuCelsius,
                    ["gpu"] = reading.GpuCelsius,
                    ["gpuInactive"] = reading.GpuInactive,
                    ["gpuPoweredDown"] = reading.GpuPoweredDown,
                    ["target"] = speed,
                });
            }
        }
        return rows;
    }

    private static CoolingPadDeviceSnapshot Snapshot => new(new string('A', 64), CoolingPadFanMode.Fixed, 1500, 50, CoolingPadLightingMode.Static)
    {
        FanConfiguration = new(CoolingPadFanOwnership.Synapse, CoolingPadFanPreset.Medium, 1500),
        LightingConfiguration = new(1, 0, 1, 0, 0, [Rgb(1, 2, 3)]),
        ActiveLightingConfiguration = new(0, 0, 2, 1, 2, [Rgb(4, 5, 6), Rgb(7, 8, 9)]),
        BrightnessRaw = 127,
        DeviceMode = CoolingPadDeviceMode.Driver,
    };

    private static async Task<JsonArray> DocumentsAsync()
    {
        var rows = new JsonArray();
        await WithDirectoryAsync(async directory =>
        {
            var store = new CoolingPadStateStore(directory, _ => { });
            async Task AddAsync(string name, Func<Task> write, Func<Task> clear)
            {
                await write();
                string path = Assert.Single(Directory.GetFiles(directory));
                rows.Add(new JsonObject
                {
                    ["document"] = name,
                    ["owner"] = Owner,
                    ["file"] = Path.GetFileName(path),
                    ["text"] = File.ReadAllText(path),
                });
                await clear();
                File.Delete(path);
            }
            CoolingPadSettings[] settings =
            [
                new(),
                new()
                {
                    FanMode = CoolingPadFanMode.Auto, FixedRpm = 2000, AllowDemandApi = true, TemperatureSource = CoolingPadTemperatureSource.Gpu,
                    AutoProfile = CoolingPadAutoProfile.Performance, CpuCurve = [new(30, 500), new(80, 3000)], LightingMode = CoolingPadLightingMode.Wave,
                    BrightnessPercent = 40, Color = Rgb(1, 2, 3), SecondaryColor = Rgb(4, 5, 6), WaveDirection = CoolingPadWaveDirection.Left,
                },
            ];
            foreach (CoolingPadSettings value in settings)
            { await AddAsync("settings", () => store.SaveSettingsAsync(Owner, value, default), () => Task.CompletedTask); }
            await AddAsync("resume", () => store.SaveResumeIntentAsync(Owner, true, default), () => Task.CompletedTask);
            CoolingPadOwnershipRecord[] records =
            [
                new(Owner, Snapshot, true, true),
                new(Owner, new(new string('B', 64)) { FanConfiguration = new(CoolingPadFanOwnership.Firmware, CoolingPadFanPreset.Off, 0) }, true, false),
                new(Owner, Snapshot with { LightingSettings = new() }, false, true),
            ];
            foreach (CoolingPadOwnershipRecord record in records)
            { await AddAsync("ownership", () => store.SaveOwnershipAsync(record, default), () => Task.CompletedTask); }
        });
        return rows;
    }

    private static async Task<JsonArray> LoadsAsync()
    {
        var rows = new JsonArray();
        await WithDirectoryAsync(async directory =>
        {
            var store = new CoolingPadStateStore(directory, _ => { });
            await store.SaveSettingsAsync(Owner, new(), default);
            string settingsPath = Assert.Single(Directory.GetFiles(directory));
            string settings = File.ReadAllText(settingsPath);
            File.Delete(settingsPath);
            await store.SaveOwnershipAsync(new(Owner, Snapshot, true, true), default);
            string ownershipPath = Assert.Single(Directory.GetFiles(directory));
            string ownership = File.ReadAllText(ownershipPath);
            File.Delete(ownershipPath);
            async Task AddAsync(string document, string path, string text, Func<Task> load)
            {
                File.WriteAllText(path, text, new UTF8Encoding(false));
                bool loads;
                try { await load(); loads = true; }
                catch (Exception exception) when (exception is not (IOException or UnauthorizedAccessException) || exception is InvalidDataException) { loads = false; }
                File.Delete(path);
                rows.Add(new JsonObject { ["document"] = document, ["text"] = text, ["loads"] = loads });
            }
            string Without(string text, string member) => System.Text.RegularExpressions.Regex.Replace(text, $"\"{member}\":(\\d+|null|true|false|\\{{[^{{}}]*\\}}),", "");
            string[] settingsTexts =
            [
                settings,
                Without(settings, "autoProfile"), Without(settings, "secondaryColor"), Without(settings, "fixedRpm"),
                """{"schemaVersion":1,"settings":{}}""", """{"schemaVersion":1}""", """{"schemaVersion":1,"settings":null}""",
                """{"settings":{}}""", """{"schemaVersion":2,"settings":{}}""", """{"schemaVersion":"1","settings":{}}""",
                """{"schemaVersion":1,"settings":{"unknown":1}}""", """{"schemaVersion":1,"settings":{},"extra":0}""",
                """{"schemaVersion":1,"settings":{"fixedRpm":1500,"fixedRpm":1500}}""",
                """{"schemaVersion":1,"settings":{"fixedRpm":1525}}""", """{"schemaVersion":1,"settings":{"fixedRpm":null}}""",
                """{"schemaVersion":1,"settings":{"fixedRpm":1500.0}}""", """{"schemaVersion":1,"settings":{"fanMode":5}}""",
                """{"schemaVersion":1,"settings":{"color":null}}""", """{"schemaVersion":1,"settings":{"color":{"r":1}}}""",
                """{"schemaVersion":1,"settings":{"color":{"r":256,"g":0,"b":0}}}""", """{"schemaVersion":1,"settings":{"cpuCurve":null}}""",
                """{"schemaVersion":1,"settings":{"cpuCurve":[{"rpm":500},{"temperatureCelsius":50,"rpm":600}]}}""",
                """{"schemaVersion":1,"settings":{"cpuCurve":[{"temperatureCelsius":40},{"temperatureCelsius":50,"rpm":600}]}}""",
                """{"schemaVersion":1,"settings":{"cpuCurve":[null,{"temperatureCelsius":50,"rpm":600}]}}""",
                "[]", "null", "{", settings + " ", settings + "x", "\uFEFF" + settings,
            ];
            foreach (string text in settingsTexts)
            { await AddAsync("settings", settingsPath, text, () => store.LoadSettingsAsync(Owner, default)); }
            string[] ownershipTexts =
            [
                ownership,
                Without(ownership, "fanChanged"), Without(ownership, "lightingChanged"), Without(Without(ownership, "fanChanged"), "lightingChanged"),
                Without(ownership, "fanConfiguration"), Without(ownership, "brightnessRaw"), Without(ownership, "lightingSettings"),
                ownership.Replace("\"deviceMode\":3", "\"deviceMode\":1"), ownership.Replace("\"deviceMode\":3", "\"deviceMode\":null"),
                ownership.Replace("\"targetRpm\":1500", "\"targetRpm\":3250"), ownership.Replace("\"targetRpm\":1500", "\"targetRpm\":1510"),
                ownership.Replace("\"targetRpm\":1500", "\"targetRpm\":0"), ownership.Replace("\"brightnessPercent\":50", "\"brightnessPercent\":101"),
                ownership.Replace("\"brightnessRaw\":127", "\"brightnessRaw\":256"), ownership.Replace("\"fanMode\":2", "\"fanMode\":5"),
                ownership.Replace("\"preset\":1", "\"preset\":7"), ownership.Replace("\"configuredRpm\":1500", "\"configuredRpm\":1510"),
                ownership.Replace("\"configuredRpm\":1500", "\"configuredRpm\":0"),
                ownership.Replace("\"effect\":2", "\"effect\":8"), ownership.Replace("\"effect\":2", "\"effect\":7"),
                ownership.Replace("\"profile\":0", "\"profile\":2"), ownership.Replace("\"region\":0", "\"region\":1"),
                ownership.Replace("\"owner\":\"" + Owner + "\"", "\"owner\":\" \""), ownership.Replace("\"owner\":\"" + Owner + "\"", "\"owner\":null"),
                ownership.Replace(new string('A', 64), new string('A', 257)), ownership.Replace(new string('A', 64), ""),
                """{"schemaVersion":1}""",
            ];
            foreach (string text in ownershipTexts)
            { await AddAsync("ownership", ownershipPath, text, () => store.LoadOwnershipAsync(default)); }
        });
        return rows;
    }

    private static async Task WithDirectoryAsync(Func<string, Task> body)
    {
        string directory = Path.Combine(Path.GetTempPath(), $"openblade-pad-vectors-{Guid.NewGuid():N}");
        Directory.CreateDirectory(directory);
        try { await body(directory); }
        finally { Directory.Delete(directory, recursive: true); }
    }
}
