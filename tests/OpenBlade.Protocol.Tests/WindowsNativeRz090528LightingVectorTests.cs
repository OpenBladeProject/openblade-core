using System.Buffers.Binary;
using System.Globalization;
using System.Runtime.CompilerServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

/// <summary>
/// Records what the managed RZ09-0528 host-rendered effects draw, for the native
/// renderers to replay. Every input is defined here and every random color comes
/// from a fixed seed, so the fixture is the same on every run. No row opens a
/// session or a device: the effects and the regional projection are pure.
/// </summary>
public sealed class WindowsNativeRz090528LightingVectorTests
{
    // The host data folder is LF on every platform (.gitattributes).
    private const string FixturePath = "tools/openblade-windows-host/tests/data/rz09-0528-lighting-effect-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_RZ09_0528_LIGHTING_VECTORS";

    private const string Comment =
        "Recorded by WindowsNativeRz090528LightingVectorTests; set "
        + "OPENBLADE_REGENERATE_NATIVE_RZ09_0528_LIGHTING_VECTORS to 1 to rewrite it. Times are TimeSpan ticks. "
        + "A frame digest is the first 16 hex digits of the SHA-256 of the logical-color flag, the 102 canvas "
        + "colors and the six payload rows of each layout byte in layouts. settings: the digest of the frame at "
        + "settingsTick, off, or refused; every settings member is the JSON text a profile stores. effects: a render step is [tick, delay, digest], with -10000 for a "
        + "held frame and null for none; a pulse step is [slot, tick, accepted]; a session step is "
        + "[pattern, lit hole or null, accepted]. canvas is the last frame of the row. sweeps: one digest over count "
        + "frames, each the flag, the canvas, the rows of one layout in turn and the delay; pulses presses key "
        + "13i mod 102 before every seventh frame i.";

    private static readonly JsonSerializerOptions Compact = new() { Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };

    private const long Millisecond = TimeSpan.TicksPerMillisecond;
    private const long Second = TimeSpan.TicksPerSecond;
    private const long Day = TimeSpan.TicksPerDay;
    private const long Frame = 333_333;
    private const long SettingsTick = 12_345_678;

    // One layout byte for each physical table.
    private static readonly byte[] Layouts = [0, 7, 8, 9, 12, 255];
    private static readonly RgbColor Red = new(0xFF, 0x00, 0x00);
    private static readonly RgbColor Teal = new(0x13, 0xA7, 0x9B);
    private static readonly RgbColor Violet = new(0x81, 0x25, 0xEF);
    private static readonly byte[] SeedA = [.. Enumerable.Range(0, 32).Select(value => (byte)value)];
    private static readonly byte[] SeedB = [.. Enumerable.Range(0, 32).Select(value => (byte)(251 - (value * 7)))];

    // What every effect is asked for: the start, single ticks, dropped and late
    // frames, and uptimes from an hour to the largest TimeSpan.
    private static readonly long[] CommonTicks =
    [
        0, 1, Frame - 1, Frame, 2 * Frame, 3 * Frame, 1_000_000, 12 * Frame + 12_345,
        37 * Second + 1_234_567, 3600 * Second + 17, 9 * Day + 7_654_321, 400 * Day + 3_333_333,
        3650 * Day + 9_999_999, long.MaxValue,
    ];

    [Fact]
    public void LightingVectors_MatchTheRecordedNativeRows()
    {
        string actual = Render();
        string path = Path.Combine(FindRepositoryRoot(), FixturePath);
        // Set this variable to rewrite the rows after a reviewed managed change,
        // then review the fixture diff and update the native renderers with it.
        if (Environment.GetEnvironmentVariable(Regenerate) == "1")
        {
            File.WriteAllText(path, actual, new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }
        Assert.Equal(File.ReadAllText(path), actual);
    }

    private static string Render()
    {
        var text = new StringBuilder("{\n");
        void Member(string name, JsonNode value) =>
            text.Append(CultureInfo.InvariantCulture, $"\"{name}\": {value.ToJsonString()},\n");
        void Rows(string name, IEnumerable<JsonObject> rows, string end) =>
            text.Append(CultureInfo.InvariantCulture, $"\"{name}\": [\n")
                .AppendJoin(",\n", rows.Select(row => row.ToJsonString(Compact))).Append("\n]").Append(end);
        Member("comment", Comment);
        Member("layouts", new JsonArray([.. Layouts.Select(value => (JsonNode)(int)value)]));
        Member("projectionFingerprint", Rz090528RegionalFrameProjection.SemanticFingerprint());
        Member("settingsTick", SettingsTick);
        Rows("settings", SettingsRows(), ",\n");
        Rows("effects", EffectRows(), ",\n");
        Rows("sweeps", SweepRows(), "\n}\n");
        return text.ToString();
    }

    private static IEnumerable<JsonObject> SettingsRows()
    {
        string timeline = Timeline((40, 1), (60, 2));
        LightingSettings audio = LightingSettingsFactory.AudioMeter(1, 50, 0);
        LightingSettings Bare(LightingEffect effect, RgbColor color, byte brightness) => new(effect, color, brightness);
        (string Name, LightingSettings Settings)[] cases =
        [
            ("off", LightingSettingsFactory.Off()),
            ("off without parameters", Bare(LightingEffect.Off, default, 0)),
            ("off with a color", Bare(LightingEffect.Off, Red, 0)),
            ("off with brightness", Bare(LightingEffect.Off, default, 10)),
            ("static", LightingSettingsFactory.Static(Teal, 1)),
            ("static without parameters", Bare(LightingEffect.Static, Violet, 100)),
            ("static at no brightness", LightingSettingsFactory.Static(Teal, 0)),
            ("static above full brightness", LightingSettingsFactory.Static(Teal, 101)),
            ("static with another color", LightingSettingsFactory.Static(Teal, 50) with { Color = Red }),
            ("static with a logo mode", LightingSettingsFactory.Static(Teal, 50) with { LogoMode = LogoLightingMode.Static }),
            ("static with an undefined logo mode", LightingSettingsFactory.Static(Teal, 50) with { LogoMode = (LogoLightingMode)9 }),
            ("spectrum", LightingSettingsFactory.SpectrumCycling(50)),
            ("spectrum without parameters", Bare(LightingEffect.Spectrum, default, 50)),
            ("spectrum with a color", Bare(LightingEffect.Spectrum, Red, 50)),
            ("spectrum with other parameters", LightingSettingsFactory.SpectrumCycling(50) with { Parameters = new FireLightingParameters() }),
            ("breathing single", LightingSettingsFactory.BreathingSingle(Teal, 50)),
            ("breathing dual", LightingSettingsFactory.BreathingDual(Teal, Violet, 50)),
            ("breathing random", LightingSettingsFactory.BreathingRandom(50)),
            ("breathing without parameters", Bare(LightingEffect.Breathing, Teal, 50)),
            ("breathing dual without a second color", Breathing(BreathingColorMode.Dual, Teal, null)),
            ("breathing single without a color", Breathing(BreathingColorMode.Single, null, null)),
            ("breathing single with a second color", Breathing(BreathingColorMode.Single, Teal, Violet)),
            ("breathing random with a color", Breathing(BreathingColorMode.Random, Teal, null)),
            ("breathing undefined mode", Breathing((BreathingColorMode)3, Teal, null)),
            ("reactive short", LightingSettingsFactory.Reactive(Teal, 50, ReactiveLightingDuration.Short)),
            ("reactive long", LightingSettingsFactory.Reactive(Teal, 50, ReactiveLightingDuration.Long)),
            ("reactive undefined duration", LightingSettingsFactory.Reactive(Teal, 50, (ReactiveLightingDuration)3)),
            ("reactive without parameters", Bare(LightingEffect.Reactive, Teal, 50)),
            ("tidal leftward", LightingSettingsFactory.Tidal(Teal, Violet, false, LightingDirection.Leftward, 50)),
            ("tidal random rightward", LightingSettingsFactory.Tidal(default, Violet, true, LightingDirection.Rightward, 50)),
            ("tidal random with a color", LightingSettingsFactory.Tidal(Teal, Violet, true, LightingDirection.Rightward, 50) with { Color = Teal }),
            ("tidal undefined direction", LightingSettingsFactory.Tidal(Teal, Violet, false, (LightingDirection)2, 50)),
            ("tidal without parameters", Bare(LightingEffect.Tidal, Teal, 50)),
            ("starlight single", LightingSettingsFactory.StarlightSingle(Teal, 50, StarlightLightingDuration.Short)),
            ("starlight dual", LightingSettingsFactory.StarlightDual(Teal, Violet, 50, StarlightLightingDuration.Medium)),
            ("starlight random", LightingSettingsFactory.StarlightRandom(50, StarlightLightingDuration.Long)),
            ("starlight undefined duration", LightingSettingsFactory.StarlightRandom(50, (StarlightLightingDuration)(-1))),
            ("starlight without parameters", Bare(LightingEffect.Starlight, Teal, 50)),
            ("wave leftward", LightingSettingsFactory.Wave(LightingDirection.Leftward, 50)),
            ("wave rightward", LightingSettingsFactory.Wave(LightingDirection.Rightward, 50)),
            ("wave undefined direction", LightingSettingsFactory.Wave((LightingDirection)2, 50)),
            ("wave without parameters", Bare(LightingEffect.Wave, default, 50)),
            ("wheel clockwise", LightingSettingsFactory.Wheel(LightingRotationDirection.Clockwise, 50)),
            ("wheel counterclockwise", LightingSettingsFactory.Wheel(LightingRotationDirection.Counterclockwise, 50)),
            ("wheel undefined direction", LightingSettingsFactory.Wheel((LightingRotationDirection)2, 50)),
            ("ripple", LightingSettingsFactory.Ripple(Teal, 50)),
            ("ripple without parameters", Bare(LightingEffect.Ripple, Teal, 50)),
            ("ambient awareness", LightingSettingsFactory.AmbientAwareness(AmbientAwarenessRegion.Bottom, 50)),
            ("ambient awareness undefined region", LightingSettingsFactory.AmbientAwareness((AmbientAwarenessRegion)5, 50)),
            ("audio meter", audio),
            ("audio meter strongest boost", audio with { Parameters = new AudioMeterLightingParameters(4, 2000) }),
            ("audio meter quarter boost", audio with { Parameters = new AudioMeterLightingParameters(2.25, 250) }),
            ("audio meter boost below one", audio with { Parameters = new AudioMeterLightingParameters(0.75, 0) }),
            ("audio meter boost above four", audio with { Parameters = new AudioMeterLightingParameters(4.25, 0) }),
            ("audio meter boost between steps", audio with { Parameters = new AudioMeterLightingParameters(1.1, 0) }),
            ("audio meter negative decay", audio with { Parameters = new AudioMeterLightingParameters(1, -250) }),
            ("audio meter decay above the maximum", audio with { Parameters = new AudioMeterLightingParameters(1, 2250) }),
            ("audio meter decay between steps", audio with { Parameters = new AudioMeterLightingParameters(1, 100) }),
            ("fire", LightingSettingsFactory.Fire(50)),
            ("fire with a color", LightingSettingsFactory.Fire(50) with { Color = Red }),
            ("sequence", Sequence(KeyboardLightingLayoutIds.Rz09_0528, timeline)),
            ("sequence for the RZ09-0581", Sequence(KeyboardLightingLayoutIds.Rz09_0581, timeline)),
            ("sequence for the RZ09-0530", Sequence(KeyboardLightingLayoutIds.Rz09_0530, timeline)),
            ("sequence for an unknown keyboard", Sequence("openblade.razer.unknown", timeline)),
            ("sequence for no keyboard", Sequence("", timeline)),
            ("sequence that does not decode", Sequence(KeyboardLightingLayoutIds.Rz09_0528, "T0JTUQ==")),
            ("undefined effect", Bare((LightingEffect)14, default, 50)),
        ];
        foreach ((string name, LightingSettings settings) in cases)
        {
            yield return new JsonObject
            {
                ["name"] = name,
                ["settings"] = Text(settings),
                ["expect"] = Outcome(settings),
            };
        }
    }

    private static string Outcome(LightingSettings settings)
    {
        LightingSettings normalized = LightingSettingsFactory.NormalizeLegacyOff(settings);
        try
        {
            return normalized.Effect == LightingEffect.Off && Admitted(normalized)
                ? "off"
                : Digest(Create(normalized, SeedA).RenderFrame(TimeSpan.FromTicks(SettingsTick)));
        }
        catch (Exception exception) when (exception is CapabilityUnavailableException or ArgumentException or InvalidDataException)
        {
            return "refused";
        }
    }

    private static IEnumerable<JsonObject> EffectRows()
    {
        foreach ((string name, LightingSettings settings, byte[] seed, long[] boundaries) in Specs())
        {
            IRz090528LightingEffect effect = Create(settings, seed);
            var steps = new JsonArray();
            Rz090528MatrixFrame last = Rz090528MatrixFrame.Uniform(default);
            foreach (long tick in CommonTicks.Concat(boundaries.SelectMany(value => new[] { value - 1, value, value + 1 }))
                .Append(5 * Second + 1_234_567))
            {
                last = Sample(effect, tick, steps);
            }
            yield return EffectRow(name, settings, seed, steps, last);
        }

        RgbColor color = new(0xC3, 0x5A, 0x11);
        foreach ((string name, LightingSettings settings, long lifetime) in new[]
        {
            ("reactive short", LightingSettingsFactory.Reactive(color, 50, ReactiveLightingDuration.Short), 500 * Millisecond),
            ("reactive medium", LightingSettingsFactory.Reactive(color, 50, ReactiveLightingDuration.Medium), 1500 * Millisecond),
            ("reactive long", LightingSettingsFactory.Reactive(color, 50, ReactiveLightingDuration.Long), 2000 * Millisecond),
            ("ripple", LightingSettingsFactory.Ripple(color, 50), 800 * Millisecond),
        })
        {
            yield return KeyedRow(name, settings, lifetime);
        }
        yield return SessionRow("ambient awareness", LightingSettingsFactory.AmbientAwareness(AmbientAwarenessRegion.Full, 50));
        yield return SessionRow("audio meter", LightingSettingsFactory.AudioMeter(1.5, 50, 250));
    }

    private static IEnumerable<(string Name, LightingSettings Settings, byte[] Seed, long[] Boundaries)> Specs()
    {
        long spectrum = Rz090528SpectrumEffect.CycleDuration.Ticks;
        long[] sectors = [.. Enumerable.Range(1, 7).Select(sector => spectrum * sector / 6)];
        long[] breathing = [1 * Second, 2 * Second, 35 * Second / 10, 3510 * Millisecond, 45 * Second / 10, 55 * Second / 10, 7 * Second, 9 * Second, 14 * Second, 21 * Second];
        long[] tidal = [50 * Millisecond, 25 * Millisecond, 4950 * Millisecond, 5 * Second, 10 * Second, 15 * Second];
        long[] wave = [40 * Millisecond, 20 * Millisecond, 960 * Millisecond, Second, 2 * Second];
        long[] fire = [50 * Millisecond, 1750 * Millisecond, 3500 * Millisecond, 8500 * Millisecond, 8550 * Millisecond, 17_100 * Millisecond];
        yield return ("static", LightingSettingsFactory.Static(Teal, 50), SeedA, []);
        yield return ("static without parameters", new(LightingEffect.Static, Violet, 50), SeedA, []);
        yield return ("spectrum", LightingSettingsFactory.SpectrumCycling(50), SeedA, sectors);
        yield return ("breathing single", LightingSettingsFactory.BreathingSingle(Teal, 50), SeedA, breathing);
        yield return ("breathing dual", LightingSettingsFactory.BreathingDual(Teal, Violet, 50), SeedA, breathing);
        yield return ("breathing random", LightingSettingsFactory.BreathingRandom(50), SeedA, breathing);
        yield return ("breathing random, other seed", LightingSettingsFactory.BreathingRandom(50), SeedB, breathing);
        foreach (LightingDirection direction in Enum.GetValues<LightingDirection>())
        {
            yield return ($"tidal {direction}", LightingSettingsFactory.Tidal(Teal, Violet, false, direction, 50), SeedA, tidal);
            yield return ($"tidal {direction} random", LightingSettingsFactory.Tidal(default, default, true, direction, 50), SeedA, tidal);
            yield return ($"tidal {direction} random, other seed", LightingSettingsFactory.Tidal(default, default, true, direction, 50), SeedB, tidal);
            yield return ($"wave {direction}", LightingSettingsFactory.Wave(direction, 50), SeedA, wave);
        }
        foreach (LightingRotationDirection direction in Enum.GetValues<LightingRotationDirection>())
        {
            yield return ($"wheel {direction}", LightingSettingsFactory.Wheel(direction, 50), SeedA, wave);
        }
        foreach (StarlightLightingDuration duration in Enum.GetValues<StarlightLightingDuration>())
        {
            long twinkle = Rz090528BrightnessLightingPort.StarlightDuration(duration).Ticks;
            long[] periods = [twinkle / 2, twinkle, 8 * twinkle, 9 * twinkle, 12 * twinkle];
            yield return ($"starlight single {duration}", LightingSettingsFactory.StarlightSingle(Teal, 50, duration), SeedA, periods);
            yield return ($"starlight dual {duration}", LightingSettingsFactory.StarlightDual(Teal, Violet, 50, duration), SeedA, periods);
            yield return ($"starlight random {duration}", LightingSettingsFactory.StarlightRandom(50, duration), SeedA, periods);
        }
        yield return ("fire", LightingSettingsFactory.Fire(50), SeedA, fire);
        string timeline = Timeline((1, 1), (33, 2), (250, 3), (716, 4));
        long[] cuts = [Millisecond, 34 * Millisecond, 284 * Millisecond, 1000 * Millisecond, 2000 * Millisecond];
        yield return ("sequence looped", Sequence(KeyboardLightingLayoutIds.Rz09_0528, timeline), SeedA, cuts);
        yield return ("sequence once", Sequence(KeyboardLightingLayoutIds.Rz09_0528, timeline, loop: false), SeedA, cuts);
        yield return ("sequence of one frame", Sequence(KeyboardLightingLayoutIds.Rz09_0528, Timeline((500, 9))), SeedA, [500 * Millisecond]);
    }

    // Offers every slot, renders around both ends of each pulse's life, presses a
    // key again before it faded, and presses one later than the next frame.
    private static JsonObject KeyedRow(string name, LightingSettings settings, long lifetime)
    {
        var effect = (IRz090528KeyTriggeredLightingEffect)Create(settings, SeedA);
        var steps = new JsonArray();
        void Pulse(int slot, long at) => steps.Add(new JsonObject
        {
            ["pulse"] = new JsonArray(slot, at, Accepts(() => effect.Pulse(slot, TimeSpan.FromTicks(at)))),
        });
        _ = Sample(effect, 0, steps);
        Pulse(20, Second);
        Pulse(20, -1);
        long press = Second;
        // The bands of a ripple change every 50 ms.
        foreach (long age in new[] { -1, 0, 1, 499_999, 500_000, 500_001, 1_000_000, 2_345_678, lifetime / 2, lifetime - 1, lifetime, lifetime + 1 })
        {
            _ = Sample(effect, press + age, steps);
        }
        Pulse(91, 3 * Second);
        _ = Sample(effect, 3 * Second + 777_777, steps);
        Pulse(91, 3 * Second + 777_778);
        Pulse(33, 3 * Second + 900_000);
        _ = Sample(effect, 3 * Second + 800_000, steps);
        _ = Sample(effect, 3 * Second + 777_778 + lifetime - 1, steps);
        _ = Sample(effect, 3 * Second + 900_000 + lifetime, steps);
        long late = 400 * Day;
        for (int slot = 0; slot < Rz090528MatrixFrame.SlotCount; slot++)
        {
            Pulse(slot, late + (slot * 7_919L));
        }
        Pulse(Rz090528MatrixFrame.SlotCount, late);
        Rz090528MatrixFrame last = Rz090528MatrixFrame.Uniform(default);
        for (int step = 0; step < 24; step++)
        {
            last = Sample(effect, late + (step * Frame), steps);
            if (step == 8)
            {
                last = Sample(effect, late + (step * Frame) + 111_111, steps);
            }
        }
        last = Sample(effect, late + 1_600_000, steps);
        return EffectRow(name, settings, SeedA, steps, last);
    }

    private static JsonObject SessionRow(string name, LightingSettings settings)
    {
        IRz090528LightingEffect effect = Create(settings, SeedA);
        var steps = new JsonArray();
        void Push(int pattern, int? hole)
        {
            RgbColor[] slots = Pattern(pattern);
            if (hole is { } slot)
            {
                slots[slot] = new(0, 0, 1);
            }
            var frame = new AmbientLightingFrame(slots);
            steps.Add(new JsonObject
            {
                ["session"] = new JsonArray(pattern, hole, Accepts(() =>
                {
                    if (effect is Rz090528AmbientAwarenessEffect ambient)
                    {
                        ambient.Update(frame);
                    }
                    else
                    {
                        ((Rz090528AudioMeterEffect)effect).Update(frame);
                    }
                })),
            });
        }
        _ = Sample(effect, 0, steps);
        Push(3, null);
        _ = Sample(effect, 0, steps);
        _ = Sample(effect, 9 * Day, steps);
        foreach (int hole in AmbientLightingFrame.LayoutHoleSlots)
        {
            Push(4, hole);
        }
        _ = Sample(effect, 9 * Day + 1, steps);
        Push(200, null);
        return EffectRow(name, settings, SeedA, steps, Sample(effect, 5, steps));
    }

    private static JsonObject EffectRow(
        string name, LightingSettings settings, byte[] seed, JsonArray steps, Rz090528MatrixFrame last)
    {
        var row = new JsonObject
        {
            ["name"] = name,
            ["settings"] = Text(settings),
            ["seed"] = Convert.ToHexString(seed),
            ["steps"] = steps,
        };
        // One full frame for each effect: enough to see which key is wrong.
        if (name is "static" or "spectrum" or "breathing dual" or "tidal Leftward" or "starlight random Medium"
            or "wave Rightward" or "wheel Clockwise" or "fire" or "sequence looped" or "reactive medium" or "ripple"
            or "ambient awareness")
        {
            row["canvas"] = Convert.ToHexString(Canvas(last));
        }
        return row;
    }

    // Records one frame and returns it. Managed refuses a time before the start.
    private static Rz090528MatrixFrame Sample(IRz090528LightingEffect effect, long tick, JsonArray steps)
    {
        TimeSpan elapsed = TimeSpan.FromTicks(tick);
        Assert.Throws<ArgumentOutOfRangeException>(() => effect.RenderFrame(TimeSpan.FromTicks(-1)));
        Assert.Throws<ArgumentOutOfRangeException>(() => effect.GetNextFrameDelay(TimeSpan.FromTicks(-1)));
        Rz090528MatrixFrame frame = effect.RenderFrame(elapsed);
        TimeSpan? delay = effect.GetNextFrameDelay(elapsed);
        steps.Add(new JsonObject { ["render"] = new JsonArray(tick, delay?.Ticks, Digest(frame)) });
        return frame;
    }

    private static IEnumerable<JsonObject> SweepRows()
    {
        IEnumerable<(string Name, LightingSettings Settings, byte[] Seed, bool Pulses)> specs = Specs()
            .Where(spec => Create(spec.Settings, spec.Seed).RequiresContinuousRendering)
            .Select(spec => (spec.Name, spec.Settings, spec.Seed, Pulses: false))
            .Append(("reactive long", LightingSettingsFactory.Reactive(Violet, 50, ReactiveLightingDuration.Long), SeedA, true))
            .Append(("ripple", LightingSettingsFactory.Ripple(Violet, 50), SeedA, true));
        foreach ((string name, LightingSettings settings, byte[] seed, bool pulses) in specs)
        {
            // 25 seconds at the stream's own cadence, then late frames after a month.
            foreach ((long start, long step, int count) in new[] { (0L, Frame, 750), (31 * Day + 1, 2_718_281L, 250) })
            {
                IRz090528LightingEffect effect = Create(settings, seed);
                using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
                Span<byte> wait = stackalloc byte[sizeof(long)];
                for (int index = 0; index < count; index++)
                {
                    TimeSpan elapsed = TimeSpan.FromTicks(start + (index * step));
                    if (pulses && index % 7 == 0)
                    {
                        int slot = index * 13 % Rz090528MatrixFrame.SlotCount;
                        _ = Accepts(() => ((IRz090528KeyTriggeredLightingEffect)effect).Pulse(slot, elapsed));
                    }
                    Rz090528MatrixFrame frame = effect.RenderFrame(elapsed);
                    hash.AppendData([frame.LogicalKeyColors ? (byte)1 : (byte)0]);
                    hash.AppendData(Canvas(frame));
                    AppendRows(hash, frame, Layouts[index % Layouts.Length]);
                    BinaryPrimitives.WriteInt64LittleEndian(wait, effect.GetNextFrameDelay(elapsed)?.Ticks ?? long.MinValue);
                    hash.AppendData(wait);
                }
                yield return new JsonObject
                {
                    ["name"] = name,
                    ["settings"] = Text(settings),
                    ["seed"] = Convert.ToHexString(seed),
                    ["pulses"] = pulses,
                    ["start"] = start,
                    ["step"] = step,
                    ["count"] = count,
                    ["expect"] = Convert.ToHexString(hash.GetHashAndReset()),
                };
            }
        }
    }

    // The effect managed's port builds for the settings it admits, with the seed
    // of its random colors replaced by a fixed one.
    private static IRz090528LightingEffect Create(LightingSettings settings, byte[] seed)
    {
        if (!Admitted(settings))
        {
            throw new CapabilityUnavailableException("Not admitted.");
        }
        IRz090528LightingEffect effect = CreateEffect(null, settings);
        var source = new Rz090528RandomColorPairSource(seed);
        if (effect is Rz090528BreathingEffect breathing)
        {
            BreathingSource(breathing) = source;
        }
        else if (effect is Rz090528TidalEffect tidal)
        {
            TidalSource(tidal) = source;
        }
        return effect;
    }

    // What SetLightingAsync checks before it builds an effect.
    private static bool Admitted(LightingSettings settings) =>
        LightingSettingsValidation.IsWellFormed(settings)
        && Rz090528BrightnessLightingPort.CreateCapabilities(
            staticEffectAdmitted: true, spectrumEffectAdmitted: true, allSynapseEffectsAdmitted: true)
            .LightingEffects.Contains(settings.Effect);

    [UnsafeAccessor(UnsafeAccessorKind.StaticMethod, Name = "CreateEffect")]
    private static extern IRz090528LightingEffect CreateEffect(Rz090528BrightnessLightingPort? port, LightingSettings settings);

    [UnsafeAccessor(UnsafeAccessorKind.Field, Name = "randomSource")]
    private static extern ref Rz090528RandomColorPairSource BreathingSource(Rz090528BreathingEffect effect);

    [UnsafeAccessor(UnsafeAccessorKind.Field, Name = "randomColorSource")]
    private static extern ref IRz090528RandomColorPairSource TidalSource(Rz090528TidalEffect effect);

    private static bool Accepts(Action action)
    {
        try
        {
            action();
            return true;
        }
        catch (ArgumentException)
        {
            return false;
        }
    }

    private static LightingSettings Breathing(BreathingColorMode mode, RgbColor? primary, RgbColor? secondary) =>
        new(LightingEffect.Breathing, primary ?? default, 50)
        {
            Parameters = new BreathingLightingParameters(mode, primary, secondary),
        };

    private static LightingSettings Sequence(string layoutId, string timeline, bool loop = true) =>
        new(LightingEffect.Sequence, default, 50)
        {
            Parameters = new SequenceLightingParameters(layoutId, timeline, loop),
        };

    private static string Timeline(params (int Milliseconds, int Pattern)[] frames) => KeyboardLightingSequenceCodec.Encode(
        frames.Select(frame => new KeyboardLightingSequenceFrame(frame.Milliseconds, Pattern(frame.Pattern))),
        KeyboardLightingLayoutIds.Rz09_0528);

    private static RgbColor[] Pattern(int pattern) => [.. Enumerable.Range(0, Rz090528MatrixFrame.SlotCount)
        .Select(slot => Rz090528MatrixFrame.IsHole(slot) ? default : new RgbColor(
            (byte)((slot * 5) + pattern), (byte)((slot * 11) + (pattern * 2)), (byte)((slot * 17) ^ pattern)))];

    private static string Digest(Rz090528MatrixFrame frame)
    {
        using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        hash.AppendData([frame.LogicalKeyColors ? (byte)1 : (byte)0]);
        hash.AppendData(Canvas(frame));
        foreach (byte layout in Layouts)
        {
            AppendRows(hash, frame, layout);
        }
        return Convert.ToHexString(hash.GetHashAndReset())[..16];
    }

    private static byte[] Canvas(Rz090528MatrixFrame frame)
    {
        byte[] bytes = new byte[Rz090528MatrixFrame.SlotCount * 3];
        for (int slot = 0; slot < Rz090528MatrixFrame.SlotCount; slot++)
        {
            (bytes[slot * 3], bytes[(slot * 3) + 1], bytes[(slot * 3) + 2]) = (frame[slot].Red, frame[slot].Green, frame[slot].Blue);
        }
        return bytes;
    }

    private static void AppendRows(IncrementalHash hash, Rz090528MatrixFrame frame, byte layout)
    {
        Rz090528MatrixFrame projected = Rz090528RegionalFrameProjection.Project(frame, layout);
        for (int row = 0; row < Rz090528MatrixFrame.RowCount; row++)
        {
            hash.AppendData(Rz090528MatrixRowProtocol.EncodeRow(row, projected));
        }
    }

    // The text a profile stores, whose first parameter member is the kind.
    private static string Text(LightingSettings settings) => JsonSerializer.Serialize(settings, JsonSerializerOptions.Web);

    private static string FindRepositoryRoot()
    {
        string? directory = AppContext.BaseDirectory;
        while (directory is not null && !File.Exists(Path.Combine(directory, "OpenBlade.slnx")))
        {
            directory = Directory.GetParent(directory)?.FullName;
        }
        return directory ?? throw new DirectoryNotFoundException("Could not find OpenBlade.slnx.");
    }
}
