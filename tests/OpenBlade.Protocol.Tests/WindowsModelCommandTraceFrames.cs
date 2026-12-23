using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

/// <summary>Multi-step host-rendered lighting scenarios on a clock that only the scenario moves.</summary>
internal static class TraceFrames
{
    private static readonly CancellationToken None = CancellationToken.None;
    private static readonly TimeSpan Frame = TimeSpan.FromMilliseconds(50);

    internal static IEnumerable<TraceCase> Cases(ExperimentalBladeModel model)
    {
        foreach ((string name, LightingSettings settings) in Effects(model))
        {
            // Three samples address every row and column; the pattern math itself has its own tests.
            yield return Scenario($"{name}", settings, async rig =>
            {
                await StartAsync(rig, settings);
                if (settings.Effect is LightingEffect.Reactive or LightingEffect.Ripple)
                {
                    await StepAsync(rig, "key slot=20", port => port.PulseReactiveKeyAsync(new(20), None));
                }
                await AdvanceAsync(rig, Frame);
                await AdvanceAsync(rig, TimeSpan.FromMilliseconds(950));
            });
        }
        foreach ((string start, Action<TraceFirmware> prepare) in Starts())
        {
            yield return Scenario($"Fire from {start} then relinquish", LightingSettingsFactory.Fire(100), async rig =>
            {
                await StartAsync(rig, LightingSettingsFactory.Fire(100));
                await RelinquishAsync(rig);
            }) with
            { Prepare = prepare };
            yield return Scenario($"Ambient from {start} then uniform frame then relinquish", Ambient, async rig =>
            {
                await StartAsync(rig, Ambient);
                await UniformAsync(rig, TraceCases.Red);
                await RelinquishAsync(rig);
            }) with
            { Prepare = prepare };
            yield return Scenario($"Static from {start} then relinquish", LightingSettingsFactory.Static(TraceCases.Red, 100), async rig =>
            {
                await StartAsync(rig, LightingSettingsFactory.Static(TraceCases.Red, 100));
                await RelinquishAsync(rig);
            }) with
            { Prepare = prepare };
        }
        LightingSettings fire = LightingSettingsFactory.Fire(100);
        yield return Scenario("Ambient with several uniform frames", Ambient, async rig =>
        {
            await StartAsync(rig, Ambient);
            await UniformAsync(rig, TraceCases.Red);
            await UniformAsync(rig, TraceCases.Blue);
        });
        yield return Scenario("Ambient then relinquish before any frame", Ambient, async rig =>
        {
            await StartAsync(rig, Ambient);
            await RelinquishAsync(rig);
        });
        yield return Scenario("Fire at 40% from raw=FF then relinquish", fire, async rig =>
        {
            await StartAsync(rig, LightingSettingsFactory.Fire(40));
            await RelinquishAsync(rig);
        });
        foreach ((string name, LightingSettings next) in new (string, LightingSettings)[]
        {
            ("Wheel", LightingSettingsFactory.Wheel(LightingRotationDirection.Clockwise, 100)),
            ("Ambient", Ambient),
            ("Static", LightingSettingsFactory.Static(TraceCases.Red, 100)),
            ("Off", LightingSettingsFactory.Off()),
            ("Breathing-random", LightingSettingsFactory.BreathingRandom(100)),
            ("Wave-right", LightingSettingsFactory.Wave(LightingDirection.Rightward, 100)),
        })
        {
            yield return Scenario($"Fire replaced by {name}", fire, async rig =>
            {
                await StartAsync(rig, fire);
                await StepAsync(rig, $"set {name}", port => port.SetLightingAsync(next, None));
            });
        }
        yield return Scenario("Fire then low-power close", fire, async rig =>
        {
            await StartAsync(rig, fire);
            await StepAsync(rig, "low-power close", async port => await port.InvalidateForLowPowerAsync());
        });
        yield return Scenario("Fire then restoring close", fire, async rig =>
        {
            await StartAsync(rig, fire);
            await StepAsync(rig, "restoring close", async port => await port.InvalidateAsync());
        });
        yield return Scenario("Fire then keyboard changed by another controller", fire, async rig =>
        {
            await StartAsync(rig, fire);
            rig.Firmware.Keyboard = new(4, 2);
            await AdvanceAsync(rig, Frame);
            await RelinquishAsync(rig);
        });
        yield return Scenario("Fire then vapor-chamber changed by another controller", fire, async rig =>
        {
            await StartAsync(rig, fire);
            rig.Firmware.VaporChamber = new(4, 1);
            await AdvanceAsync(rig, Frame);
            await RelinquishAsync(rig);
        }) with
        { AppliesTo = static model => model.ProductId == 0x02C7 };
        foreach ((string name, TraceEffect effect) in new (string, TraceEffect)[]
        {
            ("static", new(1, 0, 1, TraceCases.Blue)), ("breathing-dual", new(2, 0, 2, TraceCases.Blue, TraceCases.Red)),
            ("spectrum", new(3)), ("mode8", new(8)),
        })
        {
            yield return Scenario($"Fire over vapor-chamber {name} then relinquish", fire, async rig =>
            {
                await StartAsync(rig, fire);
                await RelinquishAsync(rig);
            }) with
            {
                Prepare = firmware => firmware.VaporChamber = effect,
                AppliesTo = static model => model.ProductId == 0x02C7,
            };
        }
        yield return Scenario("Fire over vapor-chamber then keyboard-only Reactive", fire, async rig =>
        {
            await StartAsync(rig, fire);
            await StepAsync(rig, "set Reactive", port => port.SetLightingAsync(
                LightingSettingsFactory.Reactive(TraceCases.Red, 100, ReactiveLightingDuration.Medium), None));
        }) with
        { AppliesTo = static model => model.ProductId == 0x02C7 };
        yield return Scenario("Fire with one refused row", fire, async rig =>
        {
            await StartAsync(rig, fire);
            rig.Firmware.Intercept = static (request, reply) =>
                request.Is(0x03, 0x0B) && request.Arguments[1] == 2 ? reply with { Loss = TraceLoss.Request } : reply;
            await AdvanceAsync(rig, Frame);
        });
        yield return Scenario("Fire with one lost row reply", fire, async rig =>
        {
            await StartAsync(rig, fire);
            rig.Firmware.Intercept = static (request, reply) =>
                request.Is(0x03, 0x0B) && request.Arguments[1] == 2 ? reply with { Loss = TraceLoss.Reply } : reply;
            await AdvanceAsync(rig, Frame);
        }) with
        { AppliesTo = static model => model.ProductId != 0x02A0 };

        // Only effects that this model renders in the host have a frame trace; refusals keep one line.
        static TraceCase Scenario(string name, LightingSettings first, Func<TraceRig, Task> run) => new(name, async rig =>
        {
            await run(rig);
            return $"owner={rig.Port.OwnershipState}";
        })
        {
            AppliesTo = model => TraceCases.IsHostRendered(model, first),
        };
    }

    private static LightingSettings Ambient { get; } = LightingSettingsFactory.AmbientAwareness(AmbientAwarenessRegion.Full, 100);

    private static IEnumerable<(string, LightingSettings)> Effects(ExperimentalBladeModel model)
    {
        RgbColor red = TraceCases.Red, blue = TraceCases.Blue;
        yield return ("Static", LightingSettingsFactory.Static(red, 100));
        yield return ("Spectrum", LightingSettingsFactory.SpectrumCycling(100));
        yield return ("Breathing-single", LightingSettingsFactory.BreathingSingle(red, 100));
        yield return ("Breathing-dual", LightingSettingsFactory.BreathingDual(red, blue, 100));
        yield return ("Wave-left", LightingSettingsFactory.Wave(LightingDirection.Leftward, 100));
        yield return ("Fire", LightingSettingsFactory.Fire(100));
        yield return ("Starlight-single", LightingSettingsFactory.StarlightSingle(red, 100, StarlightLightingDuration.Short));
        yield return ("Starlight-dual", LightingSettingsFactory.StarlightDual(red, blue, 100, StarlightLightingDuration.Medium));
        yield return ("Starlight-random", LightingSettingsFactory.StarlightRandom(100, StarlightLightingDuration.Long));
        yield return ("Tidal-left", LightingSettingsFactory.Tidal(red, blue, false, LightingDirection.Leftward, 100));
        yield return ("Tidal-random-right", LightingSettingsFactory.Tidal(red, blue, true, LightingDirection.Rightward, 100));
        yield return ("Wheel-clockwise", LightingSettingsFactory.Wheel(LightingRotationDirection.Clockwise, 100));
        yield return ("Wheel-counterclockwise", LightingSettingsFactory.Wheel(LightingRotationDirection.Counterclockwise, 100));
        yield return ("Reactive", LightingSettingsFactory.Reactive(red, 100, ReactiveLightingDuration.Medium));
        yield return ("Ripple", LightingSettingsFactory.Ripple(red, 100));
        yield return ("Ambient", Ambient);
        yield return ("AudioMeter", LightingSettingsFactory.AudioMeter(1, 100));
        string layout = model.ProductId switch
        {
            0x02A0 => KeyboardLightingLayoutIds.Rz09_0484,
            0x02C7 => KeyboardLightingLayoutIds.Rz09_0529,
            _ => KeyboardLightingLayoutIds.Rz09_0530,
        };
        yield return ("Sequence", LightingSettingsFactory.Sequence(layout, Timeline(layout), loop: true, 100));
    }

    /// <summary>A two-frame timeline whose first frame gives every key slot of the reported layout its own color.</summary>
    private static string Timeline(string layout)
    {
        int slots = layout == KeyboardLightingLayoutIds.Rz09_0529 ? Rz090529KeyboardLightingLayout.SlotCount : AmbientLightingFrame.SlotCount;
        var numbered = new RgbColor[slots];
        var single = new RgbColor[slots];
        for (int slot = 0; slot < slots; slot++)
        {
            bool key = layout == KeyboardLightingLayoutIds.Rz09_0484 ? Blade18KeyboardLightingLayout.TryGetKeyPosition(1, slot, out _, out _)
                : layout == KeyboardLightingLayoutIds.Rz09_0529 ? Rz090529KeyboardLightingLayout.IsKeySlot(slot)
                : Blade14KeyboardLightingLayout.IsKeySlot(slot);
            if (key)
            {
                numbered[slot] = new((byte)(slot + 1), 0x40, 0x20);
                single[slot] = TraceCases.Blue;
            }
        }
        return KeyboardLightingSequenceCodec.Encode([new(50, numbered), new(100, single)], layout);
    }

    private static IEnumerable<(string, Action<TraceFirmware>)> Starts() =>
    [
        ("off", static firmware => firmware.Brightness = 0),
        ("static", static firmware => firmware.Keyboard = new(1, 0, 1, TraceCases.Blue)),
        ("breathing-single", static firmware => firmware.Keyboard = new(2, 0, 1, TraceCases.Blue)),
        ("spectrum", static firmware => firmware.Keyboard = new(3)),
        ("wave-1", static firmware => firmware.Keyboard = new(4, 1)),
        ("wave-2", static firmware => firmware.Keyboard = new(4, 2)),
        ("breathing-random raw=00", static firmware => (firmware.Keyboard, firmware.Brightness) = (new(2), 0)),
        ("mode8", static firmware => firmware.Keyboard = new(8)),
    ];

    private static Task StartAsync(TraceRig rig, LightingSettings settings) =>
        StepAsync(rig, $"set {settings.Effect}", port => port.SetLightingAsync(settings, None));

    // A frame that follows another within 50 ms waits for that interval on the lighting clock.
    private static async Task UniformAsync(TraceRig rig, RgbColor color)
    {
        await AdvanceAsync(rig, Frame);
        await StepAsync(rig, $"uniform {color.Red:X2}{color.Green:X2}{color.Blue:X2}",
            port => port.PushUniformLightingFrameAsync(new(color), None));
    }

    private static Task RelinquishAsync(TraceRig rig) =>
        StepAsync(rig, "relinquish", async port => await port.RelinquishRendererAsync(None));

    /// <summary>Runs one step and waits until a started renderer has armed its next frame.</summary>
    internal static async Task StepAsync(TraceRig rig, string name, Func<ExperimentalBladePort, Task> run)
    {
        rig.Log.Note($"do {name}");
        int armed = rig.Clock.Armed;
        bool starts = name.StartsWith("set ", StringComparison.Ordinal);
        string outcome = await TraceText.OutcomeAsync(async () =>
        {
            await run(rig.Port);
            return null;
        });
        if (starts && outcome == "ok" && Animated(rig))
        {
            await WaitForRendererAsync(rig, armed);
        }
        rig.Log.Note($"got {outcome} owner={rig.Port.OwnershipState}{rig.PauseState}");
    }

    private static async Task AdvanceAsync(TraceRig rig, TimeSpan amount)
    {
        rig.Log.Note($"time +{amount.TotalMilliseconds:0}ms");
        int armed = rig.Clock.Armed;
        bool animated = Animated(rig);
        rig.Clock.Advance(amount);
        if (animated)
        {
            await WaitForRendererAsync(rig, armed);
        }
    }

    private static bool Animated(TraceRig rig) => rig.Port.OwnershipState is not (LightingRendererOwnershipState.None
        or LightingRendererOwnershipState.Static or LightingRendererOwnershipState.AmbientAwareness
        or LightingRendererOwnershipState.AudioMeter or LightingRendererOwnershipState.Faulted);

    // A renderer that lost its keyboard faults and arms no further timer.
    private static Task WaitForRendererAsync(TraceRig rig, int armed) => WaitUntilAsync(
        () => rig.Clock.Armed > armed || rig.Port.OwnershipState == LightingRendererOwnershipState.Faulted,
        TimeSpan.FromSeconds(60));
}
