using System.Globalization;
using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

/// <summary>One named operation on a freshly opened laptop in a prepared firmware state.</summary>
internal sealed record TraceCase(string Name, Func<TraceRig, Task<string?>> Run)
{
    internal TracePower Power { get; init; } = TracePower.Full;
    internal string? Sku { get; init; }
    internal Action<TraceFirmware>? Prepare { get; init; }
    internal Action<TraceRig>? PrepareRig { get; init; }
    /// <summary>Models outside this filter have no entry; another area records them.</summary>
    internal Func<ExperimentalBladeModel, bool>? AppliesTo { get; init; }

    internal static TraceCase Of(string name, Func<ExperimentalBladePort, Task> run) =>
        new(name, async rig =>
        {
            await run(rig.Port);
            return null;
        });
}

/// <summary>A write that the acknowledgement, admission and recovery areas repeat under each condition.</summary>
internal sealed record TraceWrite(string Name, Func<ExperimentalBladePort, Task> Run, Action<TraceFirmware>? Prepare = null)
{
    internal Func<ExperimentalBladePort, Task>? Before { get; init; }
}

internal static class TraceCases
{
    private static readonly CancellationToken None = CancellationToken.None;
    internal static readonly RgbColor Red = new(0x80, 0x10, 0x20);
    internal static readonly RgbColor Blue = new(0x08, 0x20, 0x90);

    // Raw mode names of the source-reviewed profiles, used only to label a starting state.
    private static readonly (byte Mode, string Name)[] Modes =
        [(0, "mode0"), (1, "mode1"), (2, "mode2"), (3, "mode3"), (4, "mode4"), (5, "mode5"), (6, "mode6"), (7, "mode7"), (8, "mode8")];

    internal static IEnumerable<TraceCase> State(ExperimentalBladeModel model)
    {
        foreach (TracePower power in new[] { TracePower.Full, TracePower.Battery })
        {
            foreach ((byte mode, string name) in Modes)
            {
                foreach (bool manual in new[] { false, true })
                {
                    yield return Performance($"{power.Name} performance {name}{(manual ? " manual" : "")}", power,
                        firmware => firmware.Select(mode, manual));
                }
            }
        }
        for (byte cpu = 0; cpu <= 4; cpu++)
        {
            for (byte gpu = 0; gpu <= 3; gpu++)
            {
                (byte c, byte g) = (cpu, gpu);
                yield return Performance($"full performance mode4 levels={cpu},{gpu}", TracePower.Full, firmware =>
                {
                    firmware.Select(4);
                    (firmware.Levels[0], firmware.Levels[1]) = (c, g);
                });
            }
        }
        foreach (byte flags in new byte[] { 0x01, 0x02, 0x04, 0x06, 0x08, 0x0A, 0x10, 0xFF })
        {
            yield return Performance($"full performance mode4 power-mode-control={flags:X2}", TracePower.Full, firmware =>
            {
                firmware.Select(4);
                firmware.PowerModeControl = flags;
            });
        }
        yield return Performance("full performance selectors-disagree-on-mode", TracePower.Full, firmware => firmware.Mode[1] = 5);
        yield return Performance("full performance selectors-disagree-on-fans", TracePower.Full, firmware => firmware.Manual[1] = 1);
        yield return Performance("full performance unknown-fan-flag", TracePower.Full,
            firmware => firmware.Manual[0] = firmware.Manual[1] = 2);
        yield return Performance("full performance mode0 manual targets=30,40", TracePower.Full, firmware =>
        {
            firmware.Select(0, true);
            firmware.Targets[1] = 40;
        });
        foreach (TracePower power in TracePower.All)
        {
            yield return new($"{power.Name} adapter", async rig =>
                (await rig.Port.QueryAdapterPowerStateAsync(None)).ToString())
            { Power = power };
        }
        foreach (byte raw in new byte[] { 0x00, 0x50, 0x64, 0x80, 0xB1, 0xB2, 0xB7, 0xBC, 0xBE, 0xD0, 0xE3, 0xE4, 0xFF })
        {
            yield return Battery($"battery raw={raw:X2}", firmware => firmware.ChargePolicy = raw);
        }
        foreach (byte flags in new byte[] { 0x00, 0x01, 0x02, 0x04, 0x08, 0x0C, 0x10 })
        {
            yield return new($"full-charge flags={flags:X2}", async rig =>
                TraceText.Of(await rig.Port.QueryTemporaryFullChargeAsync(None)))
            { Prepare = firmware => firmware.PowerModeControl = flags };
            yield return new($"local-dimming flags={flags:X2}", async rig =>
                TraceText.Of(await rig.Port.QueryLocalDimmingAsync(None)))
            { Prepare = firmware => firmware.PowerModeControl = flags };
        }
        foreach (byte[] payload in new byte[][] { [0, 0], [0, 1], [1, 0], [0, 2], [0], [1] })
        {
            yield return new($"startup-animation payload={TraceText.Bytes(payload)}", async rig =>
                TraceText.Of(await rig.Port.QueryStartupAnimationAsync(None)))
            { Prepare = firmware => firmware.Startup = payload };
        }
        foreach ((string name, TraceEffect effect) in KeyboardStates())
        {
            foreach (byte raw in new byte[] { 0xFF, 0x01, 0x00 })
            {
                yield return Lighting($"lighting {name} raw-brightness={raw:X2}", firmware =>
                {
                    firmware.Keyboard = effect;
                    firmware.Brightness = raw;
                });
            }
        }
        yield return Lighting("lighting wave-1 compact-reply", firmware =>
        {
            firmware.Keyboard = new(4, 1);
            firmware.CompactEffectReply = true;
        }) with
        { AppliesTo = item => !ExperimentalBladePort.SupportsReviewedMcuLighting(item) };
        foreach ((byte state, byte effect) in new (byte, byte)[] { (0, 0), (0, 2), (1, 0), (1, 2), (1, 1), (2, 0) })
        {
            yield return new($"logo state={state} effect={effect}", async rig =>
                (await rig.Port.ReadLogoStateAsync(None))?.ToString() ?? "unknown")
            {
                Prepare = firmware => (firmware.LogoState, firmware.LogoEffect) = (state, effect),
            };
        }
        yield return Independent("independent all", null);
        yield return Independent("independent brightness", new(Brightness: 1));
        yield return Independent("independent logo", new(LogoMode: LogoLightingMode.Off));
        yield return Independent("independent vapor-chamber", new(VaporChamberLightingEnabled: true));
        yield return Independent("independent touchpad", new(TouchpadStatusIndicatorEnabled: true));
        // A rejected optional or required register. The session keeps or loses its health as recorded.
        foreach ((byte commandClass, byte command, string read) in new (byte, byte, string)[]
        {
            (0x0D, 0x82, "performance"), (0x0D, 0x81, "manual"), (0x0D, 0x87, "custom"), (0x07, 0x8F, "custom"),
            (0x07, 0x92, "battery"), (0x07, 0x8F, "full-charge"), (0x07, 0x8F, "local-dimming"), (0x0F, 0x98, "startup"),
            (0x03, 0x83, "lighting"), (0x0F, 0x82, "lighting"), (0x03, 0x80, "independent"), (0x03, 0x82, "independent"),
            (0x07, 0x8C, "adapter"),
        })
        {
            yield return new($"{read} register {commandClass:X2}/{command:X2} not-supported", async rig =>
            {
                string? value = read switch
                {
                    "performance" or "manual" or "custom" => TraceText.Of(await rig.Port.QueryPerformanceFanStateAsync(None)),
                    "battery" => TraceText.Of(await rig.Port.QueryProtectionAsync(None)),
                    "full-charge" => TraceText.Of(await rig.Port.QueryTemporaryFullChargeAsync(None)),
                    "local-dimming" => TraceText.Of(await rig.Port.QueryLocalDimmingAsync(None)),
                    "startup" => TraceText.Of(await rig.Port.QueryStartupAnimationAsync(None)),
                    "lighting" => TraceText.Of(await rig.Port.ReadStateAsync(None)),
                    "adapter" => (await rig.Port.QueryAdapterPowerStateAsync(None)).ToString(),
                    _ => TraceText.Of(await rig.Port.ReadIndependentLightingAsync(None)),
                };
                return value;
            })
            {
                Prepare = firmware =>
                {
                    firmware.Select(read == "custom" ? (byte)4 : (byte)0, read == "manual");
                    firmware.LogoState = 1;
                    firmware.Intercept = (request, reply) => request.Is(commandClass, command)
                        ? new(5, request.Arguments) : reply;
                },
            };
        }

        static TraceCase Performance(string name, TracePower power, Action<TraceFirmware> prepare) => new(name, async rig =>
            TraceText.Of(await rig.Port.QueryPerformanceFanStateAsync(None)))
        { Power = power, Prepare = prepare };
        static TraceCase Battery(string name, Action<TraceFirmware> prepare) => new(name, async rig =>
            TraceText.Of(await rig.Port.QueryProtectionAsync(None)))
        { Prepare = prepare };
        static TraceCase Lighting(string name, Action<TraceFirmware> prepare) => new(name, async rig =>
            TraceText.Of(await rig.Port.ReadStateAsync(None)))
        { Prepare = prepare };
        static TraceCase Independent(string name, IndependentLightingSettings? fields) => new(name, async rig =>
            TraceText.Of(fields is null ? await rig.Port.ReadIndependentLightingAsync(None)
                : await rig.Port.ReadIndependentLightingAsync(fields, None)))
        { Prepare = firmware => (firmware.LogoState, firmware.LogoEffect) = (1, 2) };
    }

    private static IEnumerable<(string, TraceEffect)> KeyboardStates() =>
    [
        ("off", new(0)), ("static", new(1, 0, 1, Red)), ("breathing-random", new(2)),
        ("breathing-single", new(2, 0, 1, Red)), ("breathing-dual", new(2, 0, 2, Red, Blue)), ("spectrum", new(3)),
        ("wave-1", new(4, 1)), ("wave-2", new(4, 2)), ("mode5", new(5)), ("mode8", new(8)),
    ];

    internal static IEnumerable<TraceCase> Presets(ExperimentalBladeModel model)
    {
        PerformancePreset[] presets = Enum.GetValues<PerformancePreset>();
        foreach (TracePower power in TracePower.All)
        {
            foreach (PerformancePreset preset in presets)
            {
                yield return Preset($"{power.Name} balanced to {preset}", preset, power, static _ => { });
            }
        }
        foreach ((byte mode, string name) in Modes.Where(static item => item.Mode is > 0 and < 8))
        {
            foreach (TracePower power in new[] { TracePower.Full, TracePower.Battery })
            {
                yield return Preset($"{power.Name} {name} to Balanced", PerformancePreset.Balanced, power,
                    firmware => firmware.Select(mode));
            }
            yield return Preset($"battery {name} to BatteryBalanced", PerformancePreset.BatteryBalanced, TracePower.Battery,
                firmware => firmware.Select(mode));
            yield return Preset($"battery {name} to BatterySaver", PerformancePreset.BatterySaver, TracePower.Battery,
                firmware => firmware.Select(mode));
        }
        foreach (PerformancePreset preset in presets)
        {
            yield return Preset($"full balanced manual to {preset}", preset, TracePower.Full,
                firmware => Manual(firmware, 0, RangeOf(model, 0, TracePower.Full)));
            yield return Preset($"full mode4 maximum-fans to {preset}", preset, TracePower.Full, firmware =>
            {
                firmware.Select(4);
                firmware.PowerModeControl = 2;
            });
        }
        yield return Preset("full mode4 manual maximum-fans to Balanced", PerformancePreset.Balanced, TracePower.Full, firmware =>
        {
            Manual(firmware, 4, RangeOf(model, 4, TracePower.Full));
            firmware.PowerModeControl = 2;
        });
        yield return Preset("full mode7 manual to Balanced", PerformancePreset.Balanced, TracePower.Full, firmware => firmware.Select(7, true));
        foreach (TracePower power in TracePower.All.Skip(1))
        {
            foreach (PerformancePreset preset in new[] { PerformancePreset.Balanced, PerformancePreset.BatteryBalanced, PerformancePreset.BatterySaver })
            {
                yield return Preset($"{power.Name} mode4 maximum-fans to {preset}", preset, power, firmware =>
                {
                    firmware.Select(4);
                    firmware.PowerModeControl = 2;
                });
            }
        }
        foreach (byte flags in new byte[] { 0x01, 0x04, 0x06, 0x08, 0x0A, 0x10 })
        {
            yield return Preset($"full mode4 power-mode-control={flags:X2} to Balanced", PerformancePreset.Balanced, TracePower.Full, firmware =>
            {
                firmware.Select(4);
                firmware.PowerModeControl = flags;
            });
        }
        yield return Preset("full mode4 to Balanced second-selector-unchanged", PerformancePreset.Balanced, TracePower.Full, firmware =>
        {
            firmware.Select(4);
            firmware.Ignore = static request => request.Is(0x0D, 0x02) && request.Arguments[1] == 2;
        });

        static TraceCase Preset(string name, PerformancePreset preset, TracePower power, Action<TraceFirmware> prepare) =>
            TraceCase.Of(name, port => port.SetPerformanceAsync(preset, None)) with { Power = power, Prepare = prepare };
    }

    internal static IEnumerable<TraceCase> Custom(ExperimentalBladeModel model)
    {
        CustomPerformanceLevel[] levels = Enum.GetValues<CustomPerformanceLevel>();
        foreach (bool maximumFans in new[] { false, true })
        {
            foreach (CustomPerformanceLevel cpu in levels)
            {
                foreach (CustomPerformanceLevel gpu in levels)
                {
                    yield return Set($"full balanced to {Label(cpu, gpu, maximumFans)}", cpu, gpu, maximumFans, TracePower.Full, static _ => { });
                }
            }
        }
        foreach ((byte cpu, byte gpu) in new (byte, byte)[] { (1, 1), (0, 2), (2, 1) })
        {
            foreach (CustomPerformanceLevel nextCpu in levels)
            {
                foreach (CustomPerformanceLevel nextGpu in levels.Where(static level => level != CustomPerformanceLevel.Boost))
                {
                    yield return Set($"full mode4 levels={cpu},{gpu} to {Label(nextCpu, nextGpu, false)}", nextCpu, nextGpu, false,
                        TracePower.Full, firmware =>
                        {
                            firmware.Select(4);
                            (firmware.Levels[0], firmware.Levels[1]) = (cpu, gpu);
                        });
                }
            }
        }
        foreach (TracePower power in TracePower.All.Skip(1))
        {
            yield return Medium($"{power.Name} balanced to Medium,Medium", power, static _ => { });
            yield return Medium($"{power.Name} mode4 levels=0,1 to Medium,Medium", power, firmware =>
            {
                firmware.Select(4);
                firmware.Levels[0] = 0;
            });
            yield return Medium($"{power.Name} mode4 maximum-fans to Medium,Medium", power, firmware =>
            {
                firmware.Select(4);
                firmware.PowerModeControl = 2;
            });
        }
        foreach ((byte mode, string name) in Modes.Where(static item => item.Mode is > 0 and < 8 and not 4))
        {
            yield return Medium($"full {name} to Medium,Medium", TracePower.Full, firmware => firmware.Select(mode));
        }
        foreach (bool maximumFans in new[] { false, true })
        {
            foreach (byte flags in new byte[] { 0x01, 0x02, 0x04, 0x06, 0x08, 0x0A })
            {
                yield return Set($"full mode4 power-mode-control={flags:X2} to {Label(CustomPerformanceLevel.Medium, CustomPerformanceLevel.Medium, maximumFans)}",
                    CustomPerformanceLevel.Medium, CustomPerformanceLevel.Medium, maximumFans, TracePower.Full, firmware =>
                    {
                        firmware.Select(4);
                        firmware.PowerModeControl = flags;
                    });
            }
            yield return Set($"full balanced manual to {Label(CustomPerformanceLevel.Medium, CustomPerformanceLevel.Low, maximumFans)}",
                CustomPerformanceLevel.Medium, CustomPerformanceLevel.Low, maximumFans, TracePower.Full,
                firmware => Manual(firmware, 0, RangeOf(model, 0, TracePower.Full)));
            yield return Set($"full mode4 manual to {Label(CustomPerformanceLevel.Medium, CustomPerformanceLevel.Low, maximumFans)}",
                CustomPerformanceLevel.Medium, CustomPerformanceLevel.Low, maximumFans, TracePower.Full,
                firmware => Manual(firmware, 4, RangeOf(model, 4, TracePower.Full)));
        }
        yield return Medium("full balanced stored-levels=4,1 to Medium,Medium", TracePower.Full, firmware => firmware.Levels[0] = 4);
        yield return Medium("full balanced to Medium,Medium levels-unchanged", TracePower.Full, firmware =>
        {
            firmware.Levels[0] = 0;
            firmware.Ignore = static request => request.Is(0x0D, 0x07);
        });
        yield return TraceCase.Of("full balanced to Medium,Medium with gpu-clock-offsets", port => port.SetCustomPerformanceAsync(
            new(CustomPerformanceLevel.Medium, CustomPerformanceLevel.Medium) { GpuClockOffsets = new(0, 0) }, None));

        static string Label(CustomPerformanceLevel cpu, CustomPerformanceLevel gpu, bool maximumFans) =>
            $"{cpu},{gpu}{(maximumFans ? " maximum-fans" : "")}";
        static TraceCase Set(string name, CustomPerformanceLevel cpu, CustomPerformanceLevel gpu, bool maximumFans,
            TracePower power, Action<TraceFirmware> prepare) => TraceCase.Of(name, port =>
                port.SetCustomPerformanceAsync(new(cpu, gpu) { MaximumFans = maximumFans }, None)) with
            { Power = power, Prepare = prepare };
        static TraceCase Medium(string name, TracePower power, Action<TraceFirmware> prepare) =>
            Set(name, CustomPerformanceLevel.Medium, CustomPerformanceLevel.Medium, false, power, prepare);
    }

    internal static IEnumerable<TraceCase> Fans(ExperimentalBladeModel model)
    {
        (byte Mode, string Name)[] modes = [.. Modes.Where(static item => item.Mode < 8)];
        foreach ((byte mode, string name) in modes)
        {
            foreach (TracePower power in new[] { TracePower.Full, TracePower.Battery })
            {
                FanSpeedRange range = RangeOf(model, mode, power);
                yield return Automatic($"{power.Name} {name} manual to automatic", power, firmware => Manual(firmware, mode, range));
                yield return Targets($"{power.Name} {name} automatic to fixed minimum stored-in-range", power, range.MinimumRpm, range.MinimumRpm,
                    firmware => Stored(firmware, mode, range.MinimumRpm / 100));
                yield return Curve($"{power.Name} {name} automatic to curve", power, firmware => Stored(firmware, mode, range.MinimumRpm / 100));
            }
            FanSpeedRange full = RangeOf(model, mode, TracePower.Full);
            // Some firmware moves both fan flags with the first 0D/02 of a pair. Managed admits either answer from zone two.
            yield return Automatic($"full {name} manual to automatic shared-fan-flag", TracePower.Full, firmware =>
            {
                Manual(firmware, mode, full);
                firmware.SharedFanFlag = true;
            });
            yield return Curve($"full {name} automatic to curve shared-fan-flag", TracePower.Full, firmware =>
            {
                Stored(firmware, mode, full.MinimumRpm / 100);
                firmware.SharedFanFlag = true;
            });
            foreach ((string stored, int raw) in new[] { ("in", full.MinimumRpm / 100), ("out-of", 10) })
            {
                yield return Targets($"full {name} automatic to fixed maximum stored-{stored}-range shared-fan-flag", TracePower.Full,
                    full.MaximumRpm, full.MaximumRpm, firmware =>
                    {
                        Stored(firmware, mode, raw);
                        firmware.SharedFanFlag = true;
                    });
            }
            yield return Targets($"full {name} automatic to fixed minimum,maximum stored-out-of-range", TracePower.Full,
                full.MinimumRpm, full.MaximumRpm, firmware => Stored(firmware, mode, 10));
            yield return Targets($"full {name} automatic to fixed maximum stored-at-balanced-minimum", TracePower.Full,
                full.MaximumRpm, full.MaximumRpm, firmware => Stored(firmware, mode, RangeOf(model, 0, TracePower.Full).MinimumRpm / 100));
            yield return Targets($"full {name} automatic to fixed maximum second-stored-out-of-range", TracePower.Full,
                full.MaximumRpm, full.MaximumRpm, firmware =>
                {
                    Stored(firmware, mode, full.MinimumRpm / 100);
                    firmware.Targets[1] = 10;
                });
            yield return Targets($"full {name} automatic to fixed maximum stored-in-range", TracePower.Full,
                full.MaximumRpm, full.MaximumRpm, firmware => Stored(firmware, mode, full.MinimumRpm / 100));
            yield return Targets($"full {name} manual to fixed maximum", TracePower.Full,
                full.MaximumRpm, full.MaximumRpm, firmware => Manual(firmware, mode, full));
            yield return Targets($"full {name} automatic to fixed below-minimum", TracePower.Full,
                full.MinimumRpm - 100, full.MinimumRpm, firmware => Stored(firmware, mode, full.MinimumRpm / 100));
            yield return Targets($"full {name} automatic to fixed above-maximum", TracePower.Full,
                full.MaximumRpm, full.MaximumRpm + 100, firmware => Stored(firmware, mode, full.MinimumRpm / 100));
            yield return CurveUpdate($"full {name} manual curve-update in-range", mode, full.MinimumRpm + 100, full.MaximumRpm - 100, full);
            yield return CurveUpdate($"full {name} manual curve-update clamped", mode, 2000, 5500, full);
            foreach ((string label, byte[] raw) in new (string, byte[])[]
            {
                ("30-40-45", [0, 0, 0, 0, 0, 0, 30, 0, 40, 0, 45, 0]),
                ("58-59-60", [0, 0, 0, 0, 0, 0, 58, 0, 59, 0, 60, 0]),
                ("50-40-30", [0, 0, 0, 0, 0, 0, 50, 0, 40, 0, 30, 0]),
                ("zero", new byte[12]),
            })
            {
                if (mode is not (0 or 4))
                {
                    continue;
                }
                yield return Targets($"full {name} automatic to fixed 4000 raw-range={label}", TracePower.Full, 4000, 4000, firmware =>
                {
                    Stored(firmware, mode, 40);
                    firmware.FanRange = raw;
                });
                yield return Targets($"full {name} automatic to fixed 5000 raw-range={label} stored-out-of-range", TracePower.Full, 5000, 5000, firmware =>
                {
                    Stored(firmware, mode, 10);
                    firmware.FanRange = raw;
                });
                yield return Curve($"full {name} automatic to curve raw-range={label}", TracePower.Full, firmware =>
                {
                    Stored(firmware, mode, 40);
                    firmware.FanRange = raw;
                });
            }
        }
        FanSpeedRange balanced = RangeOf(model, 0, TracePower.Full);
        foreach (TracePower power in new[] { TracePower.Limited, TracePower.Unclassified, TracePower.Rejected, TracePower.Disagreeing })
        {
            yield return Automatic($"{power.Name} mode0 manual to automatic", power, firmware => Manual(firmware, 0, balanced));
            yield return Targets($"{power.Name} mode0 automatic to fixed minimum", power, balanced.MinimumRpm, balanced.MinimumRpm, static _ => { });
            yield return Curve($"{power.Name} mode0 automatic to curve", power, static _ => { });
            yield return CurveUpdate($"{power.Name} mode0 manual curve-update", 0, balanced.MinimumRpm, balanced.MaximumRpm, balanced) with { Power = power };
        }
        yield return Automatic("full mode0 automatic to automatic", TracePower.Full, static _ => { });
        yield return Targets("full mode0 manual to fixed unchanged", TracePower.Full, balanced.MinimumRpm, balanced.MinimumRpm,
            firmware => Manual(firmware, 0, balanced));
        yield return Targets("full mode0 automatic to fixed off-step", TracePower.Full, 4050, 4050, static _ => { });
        yield return TraceCase.Of("full mode0 automatic to fan-mode Fixed", port => port.SetFanModeAsync(FanMode.Fixed, None));
        yield return TraceCase.Of("full mode0 automatic to fan-mode Maximum", port => port.SetFanModeAsync(FanMode.Maximum, None));
        yield return new("full mode0 manual curve-update expecting Silent", async rig =>
        {
            (int first, int second) = await rig.Port.SetCurveFanTargetsAsync(PerformancePreset.Silent, 4500, 4500, None);
            return $"{first},{second}";
        })
        { Prepare = firmware => Manual(firmware, 0, balanced) };
        yield return CurveUpdate("full mode0 automatic curve-update", 0, 4500, 4500, balanced) with { Prepare = static _ => { } };
        yield return CurveUpdate("full mode0 manual curve-update below-contract", 0, 1900, 4500, balanced);
        foreach (byte flags in new byte[] { 0x02, 0x06, 0x10 })
        {
            foreach (byte mode in new byte[] { 0, 4 })
            {
                yield return Targets($"full mode{mode} power-mode-control={flags:X2} automatic to fixed 4500", TracePower.Full, 4500, 4500, firmware =>
                {
                    firmware.Select(mode);
                    firmware.PowerModeControl = flags;
                });
            }
        }
        yield return Targets("full mode0 automatic to fixed 4500 second-target-unchanged", TracePower.Full, 4500, 4500,
            firmware => firmware.Ignore = static request => request.Is(0x0D, 0x01) && request.Arguments[1] == 2);
        yield return Targets("full mode0 automatic to fixed 4500 manual-flag-unchanged", TracePower.Full, 4500, 4500,
            firmware => firmware.Ignore = static request => request.Is(0x0D, 0x02) && request.Arguments[1] == 2);

        static TraceCase Automatic(string name, TracePower power, Action<TraceFirmware> prepare) =>
            TraceCase.Of(name, port => port.SetFanModeAsync(FanMode.Automatic, None)) with { Power = power, Prepare = prepare };
        static TraceCase Targets(string name, TracePower power, int first, int second, Action<TraceFirmware> prepare) =>
            TraceCase.Of(name, port => port.SetFanTargetsAsync(first, second, None)) with { Power = power, Prepare = prepare };
        static TraceCase Curve(string name, TracePower power, Action<TraceFirmware> prepare) =>
            TraceCase.Of(name, port => port.SetFanModeAsync(FanMode.ManualCurve, None)) with { Power = power, Prepare = prepare };
        static TraceCase CurveUpdate(string name, byte mode, int first, int second, FanSpeedRange range) => new(name, async rig =>
        {
            // Take the preset name from the firmware state, as the service's curve loop does.
            ProductionPerformanceFanState state = await rig.Port.QueryPerformanceFanStateAsync(None);
            _ = rig.Log.Take();
            (int low, int high) = await rig.Port.SetCurveFanTargetsAsync(state.Performance ?? PerformancePreset.Balanced, first, second, None);
            return $"{low},{high}";
        })
        { Prepare = firmware => Manual(firmware, mode, range) };
    }

    private static void Stored(TraceFirmware firmware, byte mode, int target)
    {
        firmware.Select(mode);
        firmware.Targets[0] = firmware.Targets[1] = (byte)target;
    }

    /// <summary>Fixed fans at the lowest target that this model accepts in the mode.</summary>
    private static void Manual(TraceFirmware firmware, byte mode, FanSpeedRange range)
    {
        Stored(firmware, mode, range.MinimumRpm / 100);
        firmware.Select(mode, true);
    }

    /// <summary>The raw target one step above the lowest one that Balanced accepts.</summary>
    internal static byte SecondTarget(ExperimentalBladeModel model) =>
        (byte)(RangeOf(model, 0, TracePower.Full).MinimumRpm / 100 + 1);

    /// <summary>The reviewed software envelope of the preset that this model decodes from a raw mode.</summary>
    private static FanSpeedRange RangeOf(ExperimentalBladeModel model, byte mode, TracePower power)
    {
        IReadOnlyDictionary<PerformancePreset, FanSpeedRange> ranges = ExperimentalBladePort.GetExperimentalFanRangesByPerformancePreset(model);
        PerformancePreset[] candidates = mode switch
        {
            0 => [PerformancePreset.Balanced],
            1 => [PerformancePreset.Turbo, PerformancePreset.Gaming, PerformancePreset.Performance],
            2 => [PerformancePreset.MaximumPower, PerformancePreset.Creator, PerformancePreset.Performance],
            4 => [PerformancePreset.Custom],
            5 => [PerformancePreset.Silent],
            6 when power == TracePower.Battery => [PerformancePreset.BatteryBalanced, PerformancePreset.Balanced],
            6 => [PerformancePreset.BatteryBalanced],
            _ => [],
        };
        foreach (PerformancePreset preset in candidates)
        {
            if (ranges.TryGetValue(preset, out FanSpeedRange? range))
            {
                return range;
            }
        }
        return ExperimentalBladePort.GetExperimentalFanRange(model) ?? new(4000, 5000, 100);
    }

    internal static IEnumerable<TraceCase> BatteryPolicy(ExperimentalBladeModel model)
    {
        foreach (int percent in new[] { 0, 49, 50, 51, 55, 60, 62, 65, 70, 75, 80, 85, 90, 95, 99, 100, 101 })
        {
            yield return Limit($"limit off to {percent}", percent, static _ => { });
        }
        yield return Limit("limit 80 to 80", 80, On);
        yield return Limit("limit 80 to 60", 60, On);
        yield return Limit("limit 80 to 100", 100, On);
        yield return Off("limit 80 to off", On);
        yield return Off("limit off to off", static _ => { });
        yield return Off("limit 60 to off", firmware => firmware.ChargePolicy = 0xBC);
        yield return Limit("battery limit 80 to 60", 60, On) with { Power = TracePower.Battery };
        yield return Limit("limit raw=B1 to 60", 60, firmware => firmware.ChargePolicy = 0xB1);
        yield return Limit("limit 80 to 60 confirmed-by-third-read", 60, firmware => Delay(firmware, 2, 0xD0));
        yield return Limit("limit 80 to 60 never-confirmed", 60, firmware => Delay(firmware, int.MaxValue, 0xD0));
        yield return Limit("limit 80 to 60 unexpected-readback", 60, firmware => Delay(firmware, int.MaxValue, 0xC6));
        foreach (byte flags in new byte[] { 0x01, 0x02, 0x04, 0x08, 0x10 })
        {
            yield return Limit($"limit 80 to 60 power-mode-control={flags:X2}", 60, firmware =>
            {
                On(firmware);
                firmware.PowerModeControl = flags;
            });
        }
        yield return Limit("limit 80 to 60 power-mode-control not-supported", 60, firmware =>
        {
            On(firmware);
            firmware.Intercept = static (request, reply) => request.Is(0x07, 0x8F) ? new(5, request.Arguments) : reply;
        });
        // An undecodable 07/8F is not read again. The last decoded override still blocks a limit.
        foreach (byte flags in new byte[] { 0, 4 })
        {
            yield return new($"limit 80 to 60 after full-charge {(flags == 0 ? "off" : "on")} then undecodable", async rig =>
            {
                string before = TraceText.Of(await rig.Port.QueryTemporaryFullChargeAsync(None));
                rig.Firmware.PowerModeControl = 0x10;
                string after = TraceText.Of(await rig.Port.QueryTemporaryFullChargeAsync(None));
                rig.Log.Note($"got full-charge={before} then {after}");
                await rig.Port.SetChargeLimitAsync(60, None);
                return null;
            })
            {
                Prepare = firmware =>
                {
                    On(firmware);
                    firmware.PowerModeControl = flags;
                },
            };
        }
        foreach (bool enabled in new[] { true, false })
        {
            string direction = enabled ? "on" : "off";
            foreach (byte flags in new byte[] { 0x00, 0x01, 0x02, 0x04, 0x08, 0x0C, 0x10 })
            {
                yield return FullCharge($"full-charge {direction} limit=80 power-mode-control={flags:X2}", enabled, firmware =>
                {
                    On(firmware);
                    firmware.PowerModeControl = flags;
                });
            }
            yield return FullCharge($"full-charge {direction} limit=off", enabled, static _ => { });
            yield return FullCharge($"battery full-charge {direction} limit=80", enabled, firmware =>
            {
                On(firmware);
                firmware.PowerModeControl = enabled ? (byte)0 : (byte)4;
            }) with
            { Power = TracePower.Battery };
            yield return FullCharge($"limited full-charge {direction} limit=80", enabled, firmware =>
            {
                On(firmware);
                firmware.PowerModeControl = enabled ? (byte)0 : (byte)4;
            }) with
            { Power = TracePower.Limited };
        }
        yield return FullCharge("full-charge on limit=80 flag-unchanged", true, firmware =>
        {
            On(firmware);
            firmware.Ignore = static request => request.Is(0x07, 0x0F);
        });
        foreach (byte flags in new byte[] { 0x00, 0x04, 0x08, 0x0C, 0x09, 0x0A, 0x18, 0x02 })
        {
            yield return Dimming($"local-dimming clear power-mode-control={flags:X2}", firmware => firmware.PowerModeControl = flags);
        }
        foreach (byte panel in new byte[] { 0x00, 0x01, 0x03, 0xFF })
        {
            yield return Dimming($"local-dimming clear panel={panel:X2} power-mode-control=08", firmware =>
            {
                firmware.Panel = panel;
                firmware.PowerModeControl = 8;
            });
        }
        yield return Dimming("battery local-dimming clear power-mode-control=08", firmware => firmware.PowerModeControl = 8) with
        { Power = TracePower.Battery };
        yield return Dimming("local-dimming clear power-mode-control=0C unchanged", firmware =>
        {
            firmware.PowerModeControl = 0x0C;
            firmware.Ignore = static request => request.Is(0x07, 0x0F);
        });

        static void On(TraceFirmware firmware) => firmware.ChargePolicy = 0xD0;
        static void Delay(TraceFirmware firmware, int staleReads, byte value)
        {
            On(firmware);
            bool written = false;
            firmware.Intercept = (request, reply) =>
            {
                written |= request.Is(0x07, 0x12);
                return written && request.Is(0x07, 0x92) && staleReads-- > 0 ? new(2, [value]) : reply;
            };
        }
        static TraceCase Limit(string name, int percent, Action<TraceFirmware> prepare) =>
            TraceCase.Of(name, port => port.SetChargeLimitAsync(percent, None)) with { Prepare = prepare };
        static TraceCase Off(string name, Action<TraceFirmware> prepare) =>
            TraceCase.Of(name, port => port.SetProtectionOffAsync(None)) with { Prepare = prepare };
        static TraceCase FullCharge(string name, bool enabled, Action<TraceFirmware> prepare) =>
            TraceCase.Of(name, port => port.SetTemporaryFullChargeAsync(enabled, None)) with { Prepare = prepare };
        static TraceCase Dimming(string name, Action<TraceFirmware> prepare) =>
            TraceCase.Of(name, port => port.ClearLocalDimmingAsync(None)) with { Prepare = prepare };
    }

    internal static IEnumerable<TraceCase> HyperBoost(ExperimentalBladeModel model)
    {
        (byte Mode, PerformancePreset Preset)[] bases =
        [
            (0, PerformancePreset.Balanced), (5, PerformancePreset.Silent), (2, PerformancePreset.Performance),
            (1, PerformancePreset.Turbo), (4, PerformancePreset.Custom), (6, PerformancePreset.BatteryBalanced),
        ];
        foreach ((byte mode, PerformancePreset preset) in bases)
        {
            foreach (bool pad in new[] { true, false })
            {
                yield return Enter($"full enter from {preset} {(pad ? "with-pad" : "without-pad")}", preset, pad, pad, TracePower.Full,
                    firmware => firmware.Select(mode));
            }
            foreach (TracePower power in TracePower.All)
            {
                yield return Leave($"{power.Name} exit to {preset}", preset, power, static firmware => firmware.Select(7));
            }
        }
        yield return Enter("full enter pad-expected-but-absent", PerformancePreset.Balanced, true, false, TracePower.Full, static _ => { });
        yield return Enter("full enter pad-present-but-unexpected", PerformancePreset.Balanced, false, true, TracePower.Full, static _ => { });
        foreach (TracePower power in TracePower.All.Skip(1))
        {
            yield return Enter($"{power.Name} enter from Balanced", PerformancePreset.Balanced, false, false, power, static _ => { });
        }
        yield return Enter("full enter from Balanced already-active", PerformancePreset.Balanced, false, false, TracePower.Full,
            static firmware => firmware.Select(7));
        yield return Enter("full enter base-changed", PerformancePreset.Balanced, false, false, TracePower.Full,
            static firmware => firmware.Select(5));
        yield return Enter("full enter from Balanced manual", PerformancePreset.Balanced, false, false, TracePower.Full,
            firmware => Manual(firmware, 0, RangeOf(model, 0, TracePower.Full)));
        foreach (byte flags in new byte[] { 0x01, 0x02, 0x04, 0x06, 0x08, 0x0A, 0x10 })
        {
            yield return Enter($"full enter from Custom power-mode-control={flags:X2}", PerformancePreset.Custom, false, false, TracePower.Full, firmware =>
            {
                firmware.Select(4);
                firmware.PowerModeControl = flags;
            });
        }
        yield return Enter("full enter from Custom maximum-fans pad-connected-after-cleanup", PerformancePreset.Custom, false, false, TracePower.Full, firmware =>
        {
            firmware.Select(4);
            firmware.PowerModeControl = 2;
        }) with
        {
            PrepareRig = static rig => rig.Firmware.Received = request => rig.Native.CoolingPadPresent |= request.Is(0x07, 0x0F),
        };
        foreach (byte[] version in new byte[][] { [1, 1, 1, 2], [1, 1, 1, 3], [1, 2, 9, 0], [1, 3, 0, 0], [1, 4, 9, 9], [1, 5, 0, 0] })
        {
            yield return Enter($"full enter from Balanced mcu={string.Join('.', version)}", PerformancePreset.Balanced, false, false, TracePower.Full,
                firmware => firmware.McuVersion = version);
        }
        foreach (char letter in "SR56T")
        {
            string sku = $"{model.ModelNumber}{letter}EH3";
            yield return Enter($"full enter from Balanced sku-letter={letter}", PerformancePreset.Balanced, false, false, TracePower.Full, static _ => { }) with
            { Sku = sku };
            yield return Leave($"full exit to Balanced sku-letter={letter}", PerformancePreset.Balanced, TracePower.Full, static firmware => firmware.Select(7)) with
            { Sku = sku };
        }
        yield return Leave("full exit to Balanced manual", PerformancePreset.Balanced, TracePower.Full, static firmware => firmware.Select(7, true));
        yield return Leave("full exit to Balanced not-active", PerformancePreset.Balanced, TracePower.Full, static _ => { });
        yield return Enter("full enter from Balanced readback-unchanged", PerformancePreset.Balanced, false, false, TracePower.Full,
            static firmware => firmware.Ignore = static request => request.Is(0x0D, 0x02));

        static TraceCase Enter(string name, PerformancePreset baseMode, bool expectPad, bool padPresent, TracePower power, Action<TraceFirmware> prepare) =>
            TraceCase.Of(name, port => port.SetHyperBoostAsync(true, baseMode, expectPad, None)) with
            {
                Power = power,
                Prepare = prepare,
                PrepareRig = rig => rig.Native.CoolingPadPresent = padPresent,
            };
        static TraceCase Leave(string name, PerformancePreset baseMode, TracePower power, Action<TraceFirmware> prepare) =>
            TraceCase.Of(name, port => port.SetHyperBoostAsync(false, baseMode, false, None)) with { Power = power, Prepare = prepare };
    }

    internal static IEnumerable<TraceCase> Lighting(ExperimentalBladeModel model)
    {
        foreach (byte raw in new byte[] { 0xFF, 0x00 })
        {
            foreach (byte percent in new byte[] { 0, 1, 50, 99, 100 })
            {
                yield return Independent($"independent brightness raw={raw:X2} to {percent}", new(Brightness: percent), firmware => firmware.Brightness = raw);
            }
        }
        (LogoLightingMode Mode, byte State, byte Effect)[] logos =
            [(LogoLightingMode.Off, 0, 0), (LogoLightingMode.Static, 1, 0), (LogoLightingMode.Breathing, 1, 2)];
        foreach ((LogoLightingMode from, byte state, byte effect) in logos)
        {
            foreach (LogoLightingMode to in Enum.GetValues<LogoLightingMode>())
            {
                yield return Independent($"independent logo {from} to {to}", new(LogoMode: to),
                    firmware => (firmware.LogoState, firmware.LogoEffect) = (state, effect));
            }
        }
        yield return Independent("independent brightness 50 with logo Static", new(50, LogoLightingMode.Static), static _ => { });
        foreach (bool enabled in new[] { true, false })
        {
            foreach (byte stored in new byte[] { 0, 1 })
            {
                string change = $"{(stored == 1 ? "on" : "off")} to {(enabled ? "on" : "off")}";
                yield return Independent($"independent vapor-chamber {change}", new(VaporChamberLightingEnabled: enabled),
                    firmware => firmware.VaporChamberEnabled = stored);
                yield return Independent($"independent touchpad {change}", new(TouchpadStatusIndicatorEnabled: enabled),
                    firmware => firmware.TouchpadIndicator = stored);
            }
        }
        yield return Independent("independent all fields", new(50, LogoLightingMode.Static, false, false), static _ => { });
        yield return Independent("independent brightness raw=FF to 50 unchanged", new(Brightness: 50),
            static firmware => firmware.Ignore = static request => request.Is(0x03, 0x03));

        (string Name, LightingSettings Settings)[] effects =
        [
            ("Off", LightingSettingsFactory.Off()),
            ("Static", LightingSettingsFactory.Static(Red, 100)),
            ("Spectrum", LightingSettingsFactory.SpectrumCycling(100)),
            ("Breathing-random", LightingSettingsFactory.BreathingRandom(100)),
            ("Breathing-single", LightingSettingsFactory.BreathingSingle(Red, 100)),
            ("Breathing-dual", LightingSettingsFactory.BreathingDual(Red, Blue, 100)),
            ("Wave-left", LightingSettingsFactory.Wave(LightingDirection.Leftward, 100)),
            ("Wave-right", LightingSettingsFactory.Wave(LightingDirection.Rightward, 100)),
        ];
        (string Name, TraceEffect Effect)[] starts =
        [
            ("off", new(0)), ("static", new(1, 0, 1, Blue)), ("breathing-random", new(2)), ("breathing-single", new(2, 0, 1, Blue)),
            ("breathing-dual", new(2, 0, 2, Blue, Red)), ("wave-1", new(4, 1)), ("custom-frame", new(8)),
        ];
        foreach ((string name, LightingSettings settings) in effects)
        {
            foreach ((string start, TraceEffect effect) in starts)
            {
                yield return Effect($"effect {start} to {name}", settings, firmware => firmware.Keyboard = effect);
            }
            yield return Effect($"effect off to {name} at 40%", Dimmed(settings), static _ => { });
            yield return Effect($"effect wave-1 raw=00 to {name}", settings, static firmware =>
            {
                firmware.Keyboard = new(4, 1);
                firmware.Brightness = 0;
            });
            yield return Effect($"effect off raw=00 to {name} at 40%", Dimmed(settings), static firmware => firmware.Brightness = 0);
            yield return Effect($"battery effect off to {name}", settings, static _ => { }) with { Power = TracePower.Battery };
        }
        foreach (LogoLightingMode logo in Enum.GetValues<LogoLightingMode>())
        {
            yield return Effect($"effect off to Breathing-random with logo {logo}", LightingSettingsFactory.BreathingRandom(100) with { LogoMode = logo },
                static firmware => (firmware.LogoState, firmware.LogoEffect) = (1, 0));
            yield return Effect($"effect off to Off with logo {logo}", LightingSettingsFactory.Off() with { LogoMode = logo },
                static _ => { });
        }
        yield return Effect("effect off to Breathing-random unchanged", LightingSettingsFactory.BreathingRandom(100),
            static firmware => firmware.Ignore = static request => request.Is(0x0F, 0x02) || request.Is(0x03, 0x0A));
        yield return Effect("effect off to Breathing-random at 40% brightness-unchanged", LightingSettingsFactory.BreathingRandom(40),
            static firmware => firmware.Ignore = static request => request.Is(0x03, 0x03));

        static LightingSettings Dimmed(LightingSettings settings) =>
            settings.Effect == LightingEffect.Off ? settings : settings with { Brightness = 40 };
        static TraceCase Independent(string name, IndependentLightingSettings value, Action<TraceFirmware> prepare) =>
            TraceCase.Of(name, port => port.SetIndependentLightingAsync(value, None)) with { Prepare = prepare };
        TraceCase Effect(string name, LightingSettings settings, Action<TraceFirmware> prepare) =>
            TraceCase.Of(name, port => port.SetLightingAsync(settings, None)) with
            {
                Prepare = prepare,
                AppliesTo = item => !IsHostRendered(item, settings),
            };
    }

    /// <summary>Host-rendered settings belong to the frames area.</summary>
    internal static bool IsHostRendered(ExperimentalBladeModel model, LightingSettings settings) => settings.Effect switch
    {
        LightingEffect.Static => HasNoFirmwarePattern(model),
        LightingEffect.Off => false,
        LightingEffect.Spectrum => model.ProductId == 0x02C7,
        LightingEffect.Breathing => HasNoFirmwarePattern(model)
            && settings.Parameters is BreathingLightingParameters { ColorMode: not BreathingColorMode.Random },
        LightingEffect.Wave => HasNoFirmwarePattern(model)
            && settings.Parameters is WaveLightingParameters { Direction: LightingDirection.Leftward },
        _ => true,
    };

    private static bool HasNoFirmwarePattern(ExperimentalBladeModel model) =>
        model.ProductId is 0x029F or 0x029D or 0x02C5 or 0x02A0;

    /// <summary>One representative of each write kind that at least one source-reviewed model offers.</summary>
    internal static IEnumerable<TraceWrite> Writes(ExperimentalBladeModel model)
    {
        FanSpeedRange range = RangeOf(model, 0, TracePower.Full);
        // Start from a mode that this model decodes: Silent, or else Gaming or Custom.
        byte start = model.ProductId switch
        {
            0x0268 or 0x026F or 0x0246 => 1,
            0x0270 or 0x0234 or 0x024B or 0x024C or 0x0276 or 0x0279 or 0x0253 or 0x0245 => 4,
            _ => 5,
        };
        yield return new("preset", port => port.SetPerformanceAsync(PerformancePreset.Balanced, None), firmware => firmware.Select(start));
        yield return new("preset-clearing-maximum-fans", port => port.SetPerformanceAsync(PerformancePreset.Balanced, None), static firmware =>
        {
            firmware.Select(4);
            firmware.PowerModeControl = 2;
        });
        yield return new("custom", port => port.SetCustomPerformanceAsync(
            new(CustomPerformanceLevel.Medium, CustomPerformanceLevel.Low), None));
        yield return new("custom-maximum-fans", port => port.SetCustomPerformanceAsync(
            new(CustomPerformanceLevel.Medium, CustomPerformanceLevel.Medium) { MaximumFans = true }, None),
            static firmware => firmware.Select(4));
        yield return new("fan-automatic", port => port.SetFanModeAsync(FanMode.Automatic, None), firmware =>
        {
            firmware.Targets[0] = firmware.Targets[1] = (byte)(range.MinimumRpm / 100);
            firmware.Select(0, true);
        });
        yield return new("fan-fixed", port => port.SetFanTargetsAsync(range.MaximumRpm, range.MaximumRpm, None),
            firmware => firmware.Targets[0] = firmware.Targets[1] = (byte)(range.MinimumRpm / 100));
        yield return new("fan-fixed-targets-first", port => port.SetFanTargetsAsync(range.MaximumRpm, range.MaximumRpm, None),
            static firmware => firmware.Targets[0] = firmware.Targets[1] = 10);
        yield return new("charge-limit", port => port.SetChargeLimitAsync(80, None));
        yield return new("charge-limit-off", port => port.SetProtectionOffAsync(None), static firmware => firmware.ChargePolicy = 0xD0);
        yield return new("full-charge", port => port.SetTemporaryFullChargeAsync(true, None), static firmware => firmware.ChargePolicy = 0xD0);
        yield return new("local-dimming", port => port.ClearLocalDimmingAsync(None), static firmware => firmware.PowerModeControl = 8);
        yield return new("hyperboost-enter", port => port.SetHyperBoostAsync(true, PerformancePreset.Balanced, false, None));
        yield return new("hyperboost-exit", port => port.SetHyperBoostAsync(false, PerformancePreset.Balanced, false, None),
            static firmware => firmware.Select(7));
        yield return new("startup-animation", port => port.ApplyOneShotLaptopControlAsync(
            new(OneShotLaptopControl.StartupAnimation, Enabled: false), None));
        yield return new("independent-brightness", port => port.SetIndependentLightingAsync(new(Brightness: 50), None));
        yield return new("independent-logo", port => port.SetIndependentLightingAsync(new(LogoMode: LogoLightingMode.Breathing), None));
        yield return new("independent-vapor-chamber", port => port.SetIndependentLightingAsync(new(VaporChamberLightingEnabled: false), None));
        yield return new("independent-touchpad", port => port.SetIndependentLightingAsync(new(TouchpadStatusIndicatorEnabled: false), None));
        yield return new("effect", port => port.SetLightingAsync(LightingSettingsFactory.BreathingRandom(40), None));
        yield return new("effect-static-color", port => port.SetLightingAsync(LightingSettingsFactory.Static(Red, 100), None));
        yield return new("effect-with-logo", port => port.SetLightingAsync(
            LightingSettingsFactory.BreathingRandom(100) with { LogoMode = LogoLightingMode.Breathing }, None));
        yield return new("frame-animation", port => port.SetLightingAsync(LightingSettingsFactory.Fire(100), None));
        yield return new("frame-uniform", port => port.PushUniformLightingFrameAsync(new(Red), None))
        {
            Before = port => port.SetLightingAsync(LightingSettingsFactory.AmbientAwareness(AmbientAwarenessRegion.Full, 100), None),
        };
        yield return new("frame-restore", async port => await port.RelinquishRendererAsync(None))
        {
            Before = async port =>
            {
                await port.SetLightingAsync(LightingSettingsFactory.AmbientAwareness(AmbientAwarenessRegion.Full, 100), None);
                await port.PushUniformLightingFrameAsync(new(Red), None);
            },
        };
    }

    /// <summary>
    /// The writes whose readbacks, selector checks and re-checks the confirmation area breaks one at a time: each
    /// write kind, and the variants that alone reach a retained fan target, a dark keyboard or a restored brightness.
    /// </summary>
    internal static IEnumerable<TraceWrite> ConfirmedWrites(ExperimentalBladeModel model)
    {
        FanSpeedRange balanced = RangeOf(model, 0, TracePower.Full), custom = RangeOf(model, 4, TracePower.Full);
        TraceWrite[] variants =
        [
            new("preset-keeping-manual-fans", port => port.SetPerformanceAsync(PerformancePreset.Silent, None),
                firmware => Manual(firmware, 0, balanced)),
            new("custom-keeping-manual-fans", port => port.SetCustomPerformanceAsync(
                new(CustomPerformanceLevel.Medium, CustomPerformanceLevel.Low), None), firmware => Manual(firmware, 0, balanced)),
            new("custom-levels-keeping-manual-fans", port => port.SetCustomPerformanceAsync(
                new(CustomPerformanceLevel.Low, CustomPerformanceLevel.Low), None),
                firmware => Manual(firmware, 4, custom)),
            new("fan-curve", port => port.SetFanModeAsync(FanMode.ManualCurve, None),
                firmware => Stored(firmware, 0, balanced.MinimumRpm / 100)),
            new("fan-curve-update", port => port.SetCurveFanTargetsAsync(
                PerformancePreset.Balanced, balanced.MaximumRpm, balanced.MaximumRpm, None), firmware => Manual(firmware, 0, balanced)),
            new("fan-automatic-in-custom", port => port.SetFanModeAsync(FanMode.Automatic, None), firmware => Manual(firmware, 4, custom)),
            new("fan-fixed-in-custom", port => port.SetFanTargetsAsync(custom.MaximumRpm, custom.MaximumRpm, None),
                firmware => Stored(firmware, 4, custom.MinimumRpm / 100)),
            new("hyperboost-enter-clearing-maximum-fans", port => port.SetHyperBoostAsync(true, PerformancePreset.Custom, false, None),
                static firmware =>
                {
                    firmware.Select(4);
                    firmware.PowerModeControl = 2;
                }),
            new("effect-off", port => port.SetLightingAsync(LightingSettingsFactory.Off(), None),
                static firmware => firmware.Keyboard = new(2)),
            new("effect-static-from-dark", port => port.SetLightingAsync(LightingSettingsFactory.Static(Red, 100), None), Dark),
            new("effect-breathing-from-dark", port => port.SetLightingAsync(LightingSettingsFactory.BreathingSingle(Red, 100), None), Dark),
            new("effect-replacing-frame", port => port.SetLightingAsync(LightingSettingsFactory.BreathingRandom(40), None))
            { Before = port => ShowFrameAsync(port, 100) },
            new("frame-replacing-frame", port => port.SetLightingAsync(LightingSettingsFactory.Fire(100), None))
            { Before = port => ShowFrameAsync(port, 100) },
            new("frame-restore-with-brightness", async port => await port.RelinquishRendererAsync(None),
                static firmware => firmware.Keyboard = new(2))
            { Before = port => ShowFrameAsync(port, 40) },
            new("frame-restore-off-with-brightness", async port => await port.RelinquishRendererAsync(None))
            { Before = port => ShowFrameAsync(port, 40) },
        ];
        return Writes(model).Concat(variants);

        static void Dark(TraceFirmware firmware) => firmware.Brightness = 0;
        static async Task ShowFrameAsync(ExperimentalBladePort port, byte brightness)
        {
            await port.SetLightingAsync(LightingSettingsFactory.AmbientAwareness(AmbientAwarenessRegion.Full, brightness), None);
            await port.PushUniformLightingFrameAsync(new(Red), None);
        }
    }

    internal static IEnumerable<TraceCase> Admission(ExperimentalBladeModel model)
    {
        foreach (TraceWrite write in Writes(model))
        {
            yield return Gate("exact-host-lost", write, static rig => rig.Identity.Present = false);
            yield return Gate("service-admission-refused", write, static rig => rig.Port.SetAdditionalWriteAdmission(static () => false));
            yield return Gate("control-recovery-pending", write, static rig => rig.Port.SetRecoveryWriteAdmission(static () => false));
            yield return Gate("exact-host-lost-after-first-read", write, static rig => rig.Firmware.Received = _ => rig.Identity.Present = false);
            yield return Gate("unplugged-after-adapter-read", write, static rig => rig.Firmware.Received = request =>
                rig.Source = request.Is(0x07, 0x8C) ? PowerSource.Battery : rig.Source);
        }
        foreach (OneShotLaptopControl control in Enum.GetValues<OneShotLaptopControl>())
        {
            yield return TraceCase.Of($"one-shot {control}", port => port.ApplyOneShotLaptopControlAsync(control switch
            {
                OneShotLaptopControl.FunctionKeyPrimary => new(control, FunctionKeyMode: FunctionKeyPrimaryMode.FunctionKeys),
                _ => new(control, Enabled: false),
            }, None));
        }
        yield return TraceCase.Of("one-shot StartupAnimation unchanged", port => port.ApplyOneShotLaptopControlAsync(
            new(OneShotLaptopControl.StartupAnimation, Enabled: true), None));
        yield return TraceCase.Of("one-shot StartupAnimation on", port => port.ApplyOneShotLaptopControlAsync(
            new(OneShotLaptopControl.StartupAnimation, Enabled: true), None)) with
        { Prepare = static firmware => firmware.Startup = [0, 1] };
        yield return TraceCase.Of("one-shot StartupAnimation unreadable", port => port.ApplyOneShotLaptopControlAsync(
            new(OneShotLaptopControl.StartupAnimation, Enabled: false), None)) with
        { Prepare = static firmware => firmware.Startup = [0, 2] };
        yield return TraceCase.Of("brightness-step", port => port.StepBrightnessAsync(KeyboardBrightnessDirection.Increase, None));
        yield return TraceCase.Of("playback-mute-indicator", port => port.SetPlaybackMuteIndicatorAsync(true, None));
        yield return TraceCase.Of("ambient-frame", port => port.PushAmbientLightingFrameAsync(
            new(new RgbColor[AmbientLightingFrame.SlotCount]), None));
        yield return TraceCase.Of("uniform-frame without-owner", port => port.PushUniformLightingFrameAsync(new(Red), None));
        yield return TraceCase.Of("reactive-key without-owner", port => port.PulseReactiveKeyAsync(new(20), None));
        yield return new("relinquish without-owner", async rig => $"was={await rig.Port.RelinquishRendererAsync(None)}");

        static TraceCase Gate(string condition, TraceWrite write, Action<TraceRig> apply) => new($"{condition} {write.Name}", async rig =>
        {
            if (write.Before is { } before)
            {
                await before(rig.Port);
                _ = rig.Log.Take();
            }
            apply(rig);
            await write.Run(rig.Port);
            return null;
        })
        { Prepare = write.Prepare };
    }
}
