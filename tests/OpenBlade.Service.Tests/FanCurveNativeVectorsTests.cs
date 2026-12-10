using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;

namespace OpenBlade.Service.Tests;

// The native Service's manual fan curve (openblade-domain::fan_curve) is pinned
// against managed. Every expectation runs through the real managed rules:
// ManualFanCurve.Interpolate, FanCurveCalculator.Calculate (both overloads),
// ServiceControlRuntime.CalculateManualFanCurveTargets and
// FanCurveTemperatureFilter over a manual clock. The Rust domain test
// fan_curve_vectors replays the same file.
public sealed class FanCurveNativeVectorsTests
{
    private const string VectorsFile = "fan-curve-vectors.json";
    private const string RegenerateVariable = "OPENBLADE_REGENERATE_NATIVE_FAN_CURVE_VECTORS";

    private const string Comment =
        "Recorded by FanCurveNativeVectorsTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_FAN_CURVE_VECTORS set to this directory. "
        + "A curve row names managed curve points. An interpolation row is "
        + "ManualFanCurve.InterpolateCpu and InterpolateGpu over every temperature from "
        + "-10 to 130 C. A calculation row is FanCurveCalculator.Calculate with a range "
        + "(min, max, step) or, where range is null, the maximumRpm overload. A target row is "
        + "ServiceControlRuntime.CalculateManualFanCurveTargets over a raw and a filtered "
        + "sample. A filter row is one FanCurveTemperatureFilter step of a named sequence: "
        + "the clock advances advanceTicks (100 ns) first, reset clears the filter before the "
        + "sample, and the targets are CalculateManualFanCurveTargets for the Default curve "
        + "and the standard range over the raw and the filtered sample.";

    private static readonly string[] Sections =
        ["curves", "interpolations", "calculations", "targets", "filters"];

    private static readonly (string Name, ManualFanCurve Curve)[] Curves =
    [
        ("Default", ManualFanCurve.Default),
        ("Stepped", new(
            [new(40, 2000), new(75, 2000), new(80, 4000)],
            [new(40, 2000), new(75, 2000), new(80, 4000)],
            useHigherTemperatureForBoth: false)),
        ("Steep", new(
            [new(20, 2000), new(100, 5500)],
            [new(30, 2500), new(45, 5500)],
            useHigherTemperatureForBoth: false)),
        // Spans of 8 and 3 C put exact halves into the scaled span, where managed
        // rounds half to even before quantizing half away from zero.
        ("Ties", new(
            [new(40, 2000), new(48, 2100), new(51, 2400), new(59, 3300), new(62, 3400)],
            [new(41, 2100), new(49, 2900), new(52, 3000), new(60, 3100), new(63, 5500)],
            useHigherTemperatureForBoth: true)),
        ("Flat", new(
            [new(20, 3000), new(100, 3000)],
            [new(20, 2000), new(21, 5400)],
            useHigherTemperatureForBoth: true)),
        ("Wide", new(
            [new(20, 2000), new(30, 2300), new(40, 2600), new(50, 2900), new(60, 3200),
                new(70, 3700), new(80, 4300), new(90, 4900), new(95, 5300), new(100, 5500)],
            [new(25, 2000), new(35, 2200), new(55, 2200), new(65, 3600), new(85, 5500)],
            useHigherTemperatureForBoth: false)),
    ];

    private static readonly FanSpeedRange?[] Limits =
    [
        FanSpeedRange.Standard,
        new FanSpeedRange(2500, 4000, 100),
        null,
    ];

    // The maximumRpm overload's limit where the row's range is null.
    private const int OverloadMaximum = 3100;

    private static readonly int?[] CpuTemperatures = [null, 25, 57, 63, 86, 87, 94, 95];
    private static readonly int?[] GpuTemperatures = [null, 25, 57, 63, 86, 87];

    [Fact]
    public void NativeFanCurveVectors_MatchManaged()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateVariable);
        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, VectorsFile)
            : Path.Combine(output, VectorsFile);
        var sections = new JsonObject
        {
            ["curves"] = CurveRows(),
            ["interpolations"] = InterpolationRows(),
            ["calculations"] = CalculationRows(),
            ["targets"] = TargetRows(),
            ["filters"] = FilterRows(),
        };

        if (!string.IsNullOrEmpty(output))
        {
            // One row per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":")
                .Append(JsonValue.Create(Comment).ToJsonString());
            foreach (string section in Sections)
            {
                text.Append(",\n\"").Append(section).Append("\":[\n")
                    .AppendJoin(",\n", sections[section]!.AsArray().Select(row => row!.ToJsonString()))
                    .Append("\n]");
            }

            text.Append("\n}\n");
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }

        JsonObject recorded = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
        Assert.Equal(["comment", .. Sections], recorded.Select(member => member.Key));
        Assert.Equal(Comment, recorded["comment"]!.GetValue<string>());
        foreach (string section in Sections)
        {
            Assert.True(
                JsonNode.DeepEquals(recorded[section], sections[section]),
                $"{section} no longer matches managed.");
        }
    }

    private static JsonArray Points(IReadOnlyList<FanCurvePoint> points) =>
        new(points.Select(point => (JsonNode)new JsonArray(point.TemperatureCelsius, point.SpeedRpm)).ToArray());

    private static JsonArray CurveRows() =>
        new(Curves.Select(entry => (JsonNode)new JsonObject
        {
            ["curve"] = entry.Name,
            ["cpu"] = Points(entry.Curve.Cpu),
            ["gpu"] = Points(entry.Curve.Gpu),
            ["useHigherTemperatureForBoth"] = entry.Curve.UseHigherTemperatureForBoth,
        }).ToArray());

    private static JsonArray InterpolationRows()
    {
        var rows = new JsonArray();
        foreach ((string name, ManualFanCurve curve) in Curves)
        {
            var cpu = new JsonArray();
            var gpu = new JsonArray();
            for (int temperature = -10; temperature <= 130; temperature++)
            {
                cpu.Add(curve.InterpolateCpu(temperature));
                gpu.Add(curve.InterpolateGpu(temperature));
            }

            rows.Add(new JsonObject { ["curve"] = name, ["cpu"] = cpu, ["gpu"] = gpu });
        }

        return rows;
    }

    private static JsonNode? Range(FanSpeedRange? range) => range is null
        ? null
        : new JsonArray(range.MinimumRpm, range.MaximumRpm, range.StepRpm);

    private static JsonObject Sample(FanTemperatureReadings readings) => new()
    {
        ["cpu"] = readings.CpuCelsius,
        ["gpu"] = readings.GpuCelsius,
        ["inactive"] = readings.GpuInactive,
        ["poweredDown"] = readings.GpuPoweredDown,
    };

    private static JsonArray Result(FanTargetSpeeds targets) =>
        new(targets.Fan1Rpm, targets.Fan2Rpm, targets.FailSafe);

    private static IEnumerable<FanTemperatureReadings> Grid()
    {
        foreach (int? cpu in CpuTemperatures)
        {
            foreach (int? gpu in GpuTemperatures)
            {
                yield return new(cpu, gpu);
                yield return new(cpu, gpu, GpuInactive: true);
                yield return new(cpu, gpu, GpuPoweredDown: true);
            }
        }
    }

    private static JsonArray CalculationRows()
    {
        var rows = new JsonArray();
        foreach ((string name, ManualFanCurve curve) in Curves)
        {
            foreach (FanSpeedRange? range in Limits)
            {
                foreach (FanTemperatureReadings readings in Grid())
                {
                    FanTargetSpeeds targets = range is null
                        ? FanCurveCalculator.Calculate(curve, readings, OverloadMaximum)
                        : FanCurveCalculator.Calculate(curve, readings, range);
                    JsonObject row = Sample(readings);
                    row.Insert(0, "curve", name);
                    row["range"] = Range(range);
                    row["maximum"] = range is null ? OverloadMaximum : null;
                    row["result"] = Result(targets);
                    rows.Add(row);
                }
            }
        }

        return rows;
    }

    private static JsonArray TargetRows()
    {
        int?[] rawCpu = [null, 60, 95];
        int?[] rawGpu = [null, 50, 90];
        (int? Cpu, int? Gpu)[] filtered = [(null, null), (58, 47), (75, 80), (40, null)];
        var rows = new JsonArray();
        foreach (string name in new[] { "Default", "Steep" })
        {
            ManualFanCurve curve = Curves.Single(entry => entry.Name == name).Curve;
            foreach (FanSpeedRange range in new[] { FanSpeedRange.Standard, new FanSpeedRange(2500, 4000, 100) })
            {
                foreach (int? cpu in rawCpu)
                {
                    foreach (int? gpu in rawGpu)
                    {
                        foreach (bool poweredDown in new[] { false, true })
                        {
                            foreach ((int? filteredCpu, int? filteredGpu) in filtered)
                            {
                                var raw = new FanTemperatureReadings(cpu, gpu, GpuPoweredDown: poweredDown);
                                var smoothed = new FanTemperatureReadings(filteredCpu, filteredGpu, GpuPoweredDown: poweredDown);
                                rows.Add(new JsonObject
                                {
                                    ["curve"] = name,
                                    ["range"] = Range(range),
                                    ["raw"] = Sample(raw),
                                    ["filtered"] = Sample(smoothed),
                                    ["result"] = Result(ServiceControlRuntime.CalculateManualFanCurveTargets(
                                        curve, raw, smoothed, range)),
                                });
                            }
                        }
                    }
                }
            }
        }

        return rows;
    }

    private readonly record struct Step(long AdvanceTicks, FanTemperatureReadings Readings, bool Reset = false);

    private static IEnumerable<(string Name, Step[] Steps)> Sequences()
    {
        const long second = TimeSpan.TicksPerSecond;
        yield return ("spike", [
            new(0, new(60, 50)), new(second, new(90, 50)), new(second, new(90, 50)),
            new(second, new(60, 50)), new(second, new(60, 50)), new(second, new(60, 50))]);
        yield return ("sustained", [
            new(0, new(50, 40)), .. Enumerable.Repeat(new Step(second, new(70, 60)), 16)]);
        yield return ("falling", [
            new(0, new(80, 60)), .. Enumerable.Repeat(new Step(second, new(78, 60)), 5),
            .. Enumerable.Repeat(new Step(second, new(70, 55)), 12)]);
        yield return ("gaps", [
            new(0, new(70, 60)), new(10 * second, new(40, 30)), new(10 * second + 1, new(45, 35)),
            new(second / 2, new(50, 40)), new(-1, new(80, 75)), new(0, new(81, 76)),
            new(second, new(82, 77))]);
        yield return ("missing", [
            new(0, new(70, 60)), new(second, new(null, 62)), new(second, new(40, 64)),
            new(second, new(45, null, GpuPoweredDown: true)), new(second, new(46, 30)),
            new(second, new(47, null, GpuInactive: true)), new(second, new(48, 31))]);
        yield return ("resets", [
            new(0, new(85, 70)), new(second, new(60, 50)), new(second, new(60, 50), Reset: true),
            new(second, new(70, 55)), new(0, new(72, 57), Reset: true)]);
        yield return ("emergency", [
            new(0, new(60, 50)), new(second, new(96, 50)), new(second, new(60, 50)),
            new(second, new(60, 88)), new(second, new(60, 50))]);
        yield return ("subsecond", [
            new(0, new(55, 45)), .. Enumerable.Range(1, 30).Select(i =>
                new Step(1_234_567 * (i % 4 + 1), new(55 + i % 7 * 5, 45 + i % 5 * 6)))]);
        foreach (uint seed in new uint[] { 1, 0x5EED, 0xC0FFEE })
        {
            yield return ($"random-{seed}", Random(seed).ToArray());
        }
    }

    // A fixed linear congruential generator, so regeneration never depends on
    // a framework random algorithm.
    private static IEnumerable<Step> Random(uint seed)
    {
        uint state = seed;
        int Next(int bound)
        {
            state = unchecked(state * 1664525 + 1013904223);
            return (int)((state >> 8) % (uint)bound);
        }

        for (int index = 0; index < 150; index++)
        {
            long advance = Next(20) switch
            {
                0 => 11 * TimeSpan.TicksPerSecond + Next(50_000_000),
                1 => 0,
                _ => Next(25_000_000),
            };
            int? cpu = Next(25) == 0 ? null : 30 + Next(70);
            int? gpu = Next(20) == 0 ? null : 25 + Next(70);
            int flags = Next(6);
            yield return new Step(
                advance,
                new(cpu, gpu, GpuInactive: flags == 1, GpuPoweredDown: flags == 2),
                Reset: Next(40) == 0);
        }
    }

    private static JsonArray FilterRows()
    {
        var rows = new JsonArray();
        foreach ((string name, Step[] steps) in Sequences())
        {
            var clock = new ManualClock();
            var filter = new FanCurveTemperatureFilter(clock);
            foreach (Step step in steps)
            {
                clock.Advance(step.AdvanceTicks);
                if (step.Reset)
                {
                    filter.Reset();
                }

                FanTemperatureReadings filtered = filter.Filter(step.Readings);
                JsonObject row = Sample(step.Readings);
                row.Insert(0, "sequence", name);
                row.Insert(1, "advanceTicks", step.AdvanceTicks);
                row.Insert(2, "reset", step.Reset);
                row["filtered"] = Sample(filtered);
                row["result"] = Result(ServiceControlRuntime.CalculateManualFanCurveTargets(
                    ManualFanCurve.Default, step.Readings, filtered, FanSpeedRange.Standard));
                rows.Add(row);
            }
        }

        return rows;
    }

    private sealed class ManualClock : TimeProvider
    {
        private long ticks;
        internal void Advance(long delta) => ticks += delta;
        public override long GetTimestamp() => ticks;
        public override long TimestampFrequency => TimeSpan.TicksPerSecond;
    }
}
