using System.Globalization;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.Json.Serialization;
using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

/// <summary>
/// Records one row of device facts per admitted laptop model for the native
/// <c>openblade_domain::model</c> tables. Capabilities come from the managed
/// capability constructors. Wire facts come from the real managed ports, driven
/// against an in-memory firmware model that never opens a device. Rows hold
/// facts, never ordered command traces.
/// </summary>
[Collection("Keyboard mirror snapshots")]
public sealed class WindowsNativeModelContractVectorTests
{
    // The host data folder is LF on every platform (.gitattributes).
    private const string FixturePath = "tools/openblade-windows-host/tests/data/native-model-contracts.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_MODEL_CONTRACTS";
    private const string Status = "Status";
    private const string Echo = "Echo";

    private static readonly RgbColor Red = new(0x90, 0x10, 0x20);
    private static readonly RgbColor Blue = new(0x10, 0x20, 0x90);
    private static readonly PowerSource[] Sources =
        [PowerSource.PluggedIn, PowerSource.UsbC, PowerSource.ExternalUnknown, PowerSource.Battery];
    // Every defined 07/8F reply, and one with an undefined bit, which every
    // reader rejects.
    private static readonly byte[] PowerModeControls = [.. Enumerable.Range(0x00, 0x11).Select(value => (byte)value)];

    private static readonly JsonSerializerOptions CapabilityOptions = new(JsonSerializerDefaults.Web)
    {
        Converters = { new JsonStringEnumConverter() },
    };

    [Fact]
    public async Task ModelContracts_MatchTheRecordedNativeRows()
    {
        // Every row has its own ports and firmware. The validated port waits after
        // each write, so the rows run together.
        JsonObject[] rows = await Task.WhenAll([
            Task.Run(() => RecordValidatedAsync(ValidatedModel.Rz090581())),
            Task.Run(() => RecordValidatedAsync(ValidatedModel.Rz090528())),
            .. ExperimentalBladeModels.All.Select(model => Task.Run(() => RecordSourceReviewedAsync(model))),
        ]);
        var models = new JsonArray([.. rows]);
        Assert.Equal(
            RazerBladeModelCatalog.All.Select(model => (model.ModelNumber, "0x" + model.UsbProductId)).Order(),
            models.Select(row => ((string)row!["model"]!, (string)row["productId"]!)).Order());

        string actual = Render(models);
        string path = Path.Combine(FindRepositoryRoot(), FixturePath);
        // Set this variable to rewrite the rows after a reviewed managed change,
        // then review the fixture diff and update the native tables with it.
        if (Environment.GetEnvironmentVariable(Regenerate) == "1")
        {
            File.WriteAllText(path, actual, new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }
        Assert.Equal(File.ReadAllText(path), actual);
    }

    private static async Task<JsonObject> RecordSourceReviewedAsync(ExperimentalBladeModel model)
    {
        DeviceCapabilities enabled = ExperimentalBladePort.CreateCapabilities(model, enabled: true);
        PortFactory create = (firmware, source) => CreateExperimental(model, firmware, source);
        var row = new JsonObject
        {
            ["model"] = model.ModelNumber,
            ["productId"] = Hex(model.ProductId),
            ["productName"] = model.ProductName,
            ["basis"] = nameof(BladeSupportBasis.SourceReviewed),
            // Source-reviewed control interfaces are found by a functional probe.
            ["controlUsage"] = null,
            ["capabilitiesEnabled"] = Project(enabled),
            ["capabilitiesDisabled"] = Project(ExperimentalBladePort.CreateCapabilities(model, enabled: false)),
        };
        await RecordThermalAsync(row, create, enabled);
        row["fanMetadataBounds"] = await RecordFanMetadataAsync(model, enabled);
        await RecordPowerAsync(row, create, enabled, sourceReviewed: true);
        row["localDimmingMiniLed"] = new JsonObject
        {
            ["enabled"] = Project(ExperimentalBladePort.WithLocalDimmingAdmission(
                enabled, model, writesAllowed: true, miniLedPanel: true))["localDimming"]?.DeepClone(),
            ["paused"] = Project(ExperimentalBladePort.WithLocalDimmingAdmission(
                ExperimentalBladePort.CreateCapabilities(model, enabled: false), model,
                writesAllowed: false, miniLedPanel: true))["localDimming"]?.DeepClone(),
        };
        row["hyperBoostEntry"] = enabled.HyperBoostAccess == DeviceFeatureAccess.ReadWrite
            ? new JsonObject
            {
                ["minimumMcuVersion"] = ExperimentalBladePort.HyperBoostMinimumMcuFirmware(model).ToString(),
                ["refusedSkuCharacters"] = Text($"{HyperBoostSystemSkuPolicy.VendorSkuCharacterIndex}:" + string.Concat(
                    Enumerable.Range('0', 10).Concat(Enumerable.Range('A', 26)).Select(value => (char)value)
                        .Where(character => !HyperBoostSystemSkuPolicy.AllowsEntry(HyperBoostSystemSkuPolicy.Evaluate(
                            model.ProductId,
                            new string('_', HyperBoostSystemSkuPolicy.VendorSkuCharacterIndex) + character))))),
                ["unreadableSkuAdmitted"] = HyperBoostSystemSkuPolicy.AllowsEntry(
                    HyperBoostSystemSkuPolicy.Evaluate(model.ProductId, systemSku: null)),
            }
            : null;
        row["lighting"] = await RecordLightingAsync(model);
        row["fanStop"] = RecordFanStop(model.ModelNumber, model.ProductId, model.ProductName);
        return row;
    }

    private static async Task<JsonObject> RecordValidatedAsync(ValidatedModel model)
    {
        var row = new JsonObject
        {
            ["model"] = model.ModelNumber,
            ["productId"] = Hex(model.Handle.ProductId),
            ["productName"] = model.ProductName,
            ["basis"] = nameof(BladeSupportBasis.PhysicallyValidated),
            ["controlUsage"] = $"{model.Handle.UsagePage:X4}:{model.Handle.Usage:X4}",
            ["capabilities"] = Project(model.Capabilities),
            ["lightingCapabilities"] = Project(model.Lighting),
            // Both lighting ports read brightness and logo state with these arguments.
            ["lighting"] = new JsonObject
            {
                ["brightnessQuery"] = Convert.ToHexString(LightingBrightnessProtocol.QueryArguments),
                ["logoQuery"] = Convert.ToHexString(model.LogoQuery),
            },
        };
        await RecordThermalAsync(row, model.Create, model.Capabilities);
        await RecordPowerAsync(row, model.Create, model.Capabilities, sourceReviewed: false);
        row["fanStop"] = RecordFanStop(model.ModelNumber, model.Handle.ProductId, model.ProductName);
        return row;
    }

    private static async Task RecordThermalAsync(
        JsonObject row, PortFactory create, DeviceCapabilities capabilities)
    {
        PerformancePreset[] presets = capabilities.PerformancePresets.Order().ToArray();
        var requests = new Firmware();
        await using (IProductionBatteryPort port = create(requests, PowerSource.PluggedIn))
        {
            // One session cycles its own identifiers past every model's maximum.
            for (int read = 0; read < 260 && await QueryStateAsync(port) is not null; read++)
            {
            }
        }
        row["transactionIds"] = $"{requests.Transactions.Min()}..{requests.Transactions.Max()}";

        // The selector byte each preset writes, by power source.
        foreach (PowerSource source in Sources)
        {
            var written = new List<string>();
            foreach (PerformancePreset preset in presets)
            {
                Firmware firmware = await SetPresetAsync(create, preset, source);
                if (firmware.Writes.Count > 0)
                {
                    written.Add($"{preset}={firmware.Mode[0]}");
                }
            }
            row[$"presetSelectors{source}"] = Text(string.Join(' ', written));
        }

        foreach (PowerSource source in Sources)
        {
            // Every pair of 0..8 and 0..2 that is not listed is refused.
            var decoded = new List<string>();
            for (byte mode = 0; mode <= 8; mode++)
            {
                for (byte flag = 0; flag <= 2; flag++)
                {
                    if (await DecodeAsync(create, source, mode, flag, mode, flag) is not "Rejected" and var state)
                    {
                        decoded.Add($"{mode}/{flag}={state}");
                    }
                }
            }
            row[$"decode{source}"] = Text(string.Join(' ', decoded));
        }
        row["decodeSelectorDisagreement"] =
            $"{await DecodeAsync(create, PowerSource.PluggedIn, 0, 0, 5, 0)} "
            + await DecodeAsync(create, PowerSource.PluggedIn, 0, 0, 0, 1);
        // Stored levels the model does not offer read as Custom without levels.
        var readable = new List<string>();
        var unoffered = new List<string>();
        for (byte cpu = 0; cpu <= 4; cpu++)
        {
            for (byte gpu = 0; gpu <= 4; gpu++)
            {
                var firmware = new Firmware { Mode = [4, 4], Levels = [cpu, gpu] };
                await using IProductionBatteryPort port = create(firmware, PowerSource.PluggedIn);
                if (await QueryStateAsync(port) is { } state)
                {
                    Assert.Equal(PerformancePreset.Custom, state.Performance);
                    Assert.NotEqual(state.CustomPerformance is null, state.UnofferedCustomPerformance is null);
                    (state.CustomPerformance is null ? unoffered : readable).Add($"{cpu}/{gpu}");
                }
            }
        }
        row["readableCustomLevels"] = Text(string.Join(' ', readable));
        row["unofferedCustomLevels"] = Text(string.Join(' ', unoffered));

        row["maximumFans"] = await RecordMaximumFansAsync(create, capabilities);
        row["queryProfiles"] = await RecordQueryProfilesAsync(create, capabilities);
        row["acknowledgement"] = await RecordAcknowledgementsAsync(create, capabilities);

        foreach (PowerSource source in Sources)
        {
            foreach (FanMode mode in new[] { FanMode.Automatic, FanMode.Fixed, FanMode.ManualCurve })
            {
                row[$"fans{mode}{source}"] = await RecordFanEntryAsync(create, capabilities, presets, source, mode);
            }
        }
        row["fansByPowerModeControl"] = await RecordFansByPowerModeControlAsync(row, create, capabilities, presets);
    }

    // The 07/0F byte that a Custom request with or without maximum fans writes, and
    // the one that a change to another preset writes first ("leave"), or what
    // managed does instead. Custom with Automatic fans has every 07/8F byte; the
    // other confirmed 0D/82 states have the ones that differ.
    private static async Task<JsonNode?> RecordMaximumFansAsync(PortFactory create, DeviceCapabilities capabilities)
    {
        if (capabilities.CustomPerformance?.SupportsMaximumFans != true)
        {
            return null;
        }
        PerformancePreset batteryTarget = capabilities.PerformancePresets.Contains(PerformancePreset.BatteryBalanced)
            ? PerformancePreset.BatteryBalanced : PerformancePreset.Silent;
        (string Name, Func<IProductionBatteryPort, PowerSource, Task> Operation)[] requests =
        [
            ("on", (port, _) => SetCustomAsync(port, maximumFans: true)),
            ("off", (port, _) => SetCustomAsync(port, maximumFans: false)),
            ("leave", (port, source) => port.SetPerformanceAsync(
                source == PowerSource.Battery ? batteryTarget : PerformancePreset.Silent, CancellationToken.None)),
        ];
        var outcomes = new JsonObject();
        foreach ((string name, Func<IProductionBatteryPort, PowerSource, Task> operation) in requests)
        {
            foreach (PowerSource source in Sources)
            {
                outcomes[$"{name}/{source}"] = await RecordByPowerModeControlAsync(
                    flags => RecordAsync(4, 0, flags, source, operation));
            }
            foreach ((byte mode, byte fan) in new (byte, byte)[] { (4, 1), (0, 0), (0, 1), (5, 0), (5, 1), (7, 0), (7, 1) })
            {
                var states = new List<string>();
                foreach (PowerSource source in Sources)
                {
                    foreach (byte flags in new byte[] { 0x00, 0x02, 0x06 })
                    {
                        states.Add($"{source}/{flags:X2}={await RecordAsync(mode, fan, flags, source, operation)}");
                    }
                }
                outcomes[$"{name}/{mode}/{fan}"] = Text(string.Join(' ', states));
            }
        }
        return outcomes;

        static Task SetCustomAsync(IProductionBatteryPort port, bool maximumFans) => port.SetCustomPerformanceAsync(
            new(CustomPerformanceLevel.Low, CustomPerformanceLevel.Low) { MaximumFans = maximumFans },
            CancellationToken.None);
        Task<string> RecordAsync(byte mode, byte fan, byte flags, PowerSource source,
            Func<IProductionBatteryPort, PowerSource, Task> operation)
        {
            var firmware = new Firmware { Mode = [mode, mode], Fan = [fan, fan], PowerModeControl = flags };
            // Stored targets that the preset admits, where it has a range.
            PerformancePreset? preset = mode switch
            {
                0 => PerformancePreset.Balanced,
                5 => PerformancePreset.Silent,
                _ => null,
            };
            if (preset is { } ranged && capabilities.GetFanIntentSpeedRange(ranged) is { } range)
            {
                Array.Fill(firmware.Targets, (byte)(range.MinimumRpm / 100));
            }
            return OutcomeAsync(create, firmware, source, 0x0F, port => operation(port, source));
        }
    }

    // Whether each fan mode has the same entries, on every source, over a 07/8F
    // byte other than 00: maximum fans, temporary full charge, or an undefined one.
    // Automatic has no undefined case, because Custom then has no confirmed state.
    private static async Task<string> RecordFansByPowerModeControlAsync(JsonObject row, PortFactory create,
        DeviceCapabilities capabilities, PerformancePreset[] presets)
    {
        var outcomes = new List<string>();
        foreach (FanMode mode in new[] { FanMode.Automatic, FanMode.Fixed, FanMode.ManualCurve })
        {
            foreach (byte flags in mode == FanMode.Automatic ? new byte[] { 0x02, 0x04 } : [0x02, 0x04, 0x10])
            {
                bool same = true, refused = true;
                foreach (PowerSource source in Sources)
                {
                    JsonNode? entries = await RecordFanEntryAsync(create, capabilities, presets, source, mode, flags);
                    same &= JsonNode.DeepEquals(entries, row[$"fans{mode}{source}"]);
                    refused &= entries is null;
                }
                Assert.NotEqual(same, refused);
                outcomes.Add($"{mode}/{flags:X2}={(same ? "Same" : "Refused")}");
            }
        }
        return string.Join(' ', outcomes);
    }

    private static async Task<JsonNode?> RecordByPowerModeControlAsync(Func<byte, Task<string>> outcome,
        Func<byte, bool>? recorded = null)
    {
        var outcomes = new List<string>();
        foreach (byte flags in PowerModeControls.Where(flags => recorded?.Invoke(flags) != false))
        {
            outcomes.Add($"{flags:X2}={await outcome(flags)}");
        }
        return Text(string.Join(' ', outcomes));
    }

    // The one class 07 byte an operation writes. "InEffect" finished without that
    // write, and "Refused" stopped before any write.
    private static async Task<string> OutcomeAsync(PortFactory create, Firmware firmware, PowerSource source,
        byte commandId, Func<IProductionBatteryPort, Task> operation)
    {
        await using IProductionBatteryPort port = create(firmware, source);
        if (!await AttemptAsync(firmware, () => operation(port)))
        {
            return "Refused";
        }
        Write[] writes = [.. firmware.Writes.Where(write => write.Class == 0x07 && write.Id == commandId)];
        return writes.Length == 0 ? "InEffect"
            : Assert.Single(writes).Arguments[0].ToString("X2", CultureInfo.InvariantCulture);
    }

    // Presets whose confirmed state admits this fan mode, with the selector byte
    // and per-fan target that the write leaves behind. Every model can report the
    // two battery modes, so Automatic also starts from the ones it does not offer.
    private static async Task<JsonNode?> RecordFanEntryAsync(PortFactory create, DeviceCapabilities capabilities,
        PerformancePreset[] presets, PowerSource source, FanMode mode, byte powerModeControl = 0)
    {
        var admitted = new List<string>();
        PerformancePreset[] reported = mode == FanMode.Automatic
            ? [.. presets.Union([PerformancePreset.BatterySaver, PerformancePreset.BatteryBalanced]).Order()] : presets;
        foreach (PerformancePreset preset in reported)
        {
            byte raw = preset == PerformancePreset.BatterySaver ? (byte)3 : (byte)6;
            Firmware firmware = presets.Contains(preset)
                ? await SetPresetAsync(create, preset, PowerSource.PluggedIn)
                : new Firmware { Mode = [raw, raw] };
            if (mode == FanMode.Automatic)
            {
                firmware.Fan = [1, 1];
            }
            firmware.PowerModeControl = powerModeControl;
            firmware.Writes.Clear();
            int rpm = capabilities.GetFanIntentSpeedRange(preset)?.MinimumRpm
                ?? FanControlSettings.MinimumSpeedRpm;
            await using IProductionBatteryPort port = create(firmware, source);
            bool applied = await AttemptAsync(firmware, () => port.SetFanControlAsync(
                FanSettings(mode, rpm), CancellationToken.None));
            if (applied)
            {
                Assert.Equal(mode == FanMode.Automatic ? 0 : 1, firmware.Fan[0]);
                admitted.Add($"{preset}={firmware.Mode[0]}"
                    + (mode == FanMode.Automatic ? string.Empty : $"@{firmware.Targets[0] * 100}"));
            }
        }
        return Text(string.Join(' ', admitted));
    }

    private static async Task<JsonObject> RecordQueryProfilesAsync(
        PortFactory create, DeviceCapabilities capabilities)
    {
        var requests = new Firmware();
        if (capabilities.CustomPerformance is not null)
        {
            requests.Mode = [4, 4];
        }
        await using (IProductionBatteryPort port = create(requests, PowerSource.PluggedIn))
        {
            _ = await QueryStateAsync(port);
        }
        requests.Mode = [0, 0];
        if (capabilities.FanSpeedRange is { } range)
        {
            await using IProductionBatteryPort port = create(requests, PowerSource.PluggedIn);
            Assert.True(await AttemptAsync(requests, () => port.SetFanControlAsync(
                FanSettings(FanMode.Fixed, range.MinimumRpm),
                CancellationToken.None)));
        }
        return new JsonObject
        {
            ["selector"] = requests.RequestProfile(0x0D, 0x82),
            ["selectorEchoRequired"] = await DecodeAsync(create, PowerSource.PluggedIn, 0, 0, 0, 0,
                foreignProfile: true) == "Rejected",
            ["customLevel"] = requests.RequestProfile(0x0D, 0x87),
            ["fanTarget"] = requests.RequestProfile(0x0D, 0x81),
            ["fanMetadata"] = requests.RequestProfile(0x0D, 0x83),
        };
    }

    // "Status" accepts a matching successful reply without data. "Echo" requires
    // the reply to repeat the request.
    private static async Task<JsonObject> RecordAcknowledgementsAsync(
        PortFactory create, DeviceCapabilities capabilities)
    {
        // A model without another plain preset offers Custom, and leaves it for Balanced.
        PerformancePreset other = capabilities.PerformancePresets.Order()
            .Where(preset => preset is not (PerformancePreset.Balanced or PerformancePreset.Custom
                or PerformancePreset.BatterySaver or PerformancePreset.BatteryBalanced))
            .FirstOrDefault(PerformancePreset.Balanced);
        async Task<JsonNode?> ProbeAsync(bool present, byte commandClass, byte commandId, Firmware firmware,
            Func<IProductionBatteryPort, Task> operation)
        {
            if (!present)
            {
                return null;
            }
            firmware.StatusOnly = (commandClass, commandId);
            await using IProductionBatteryPort port = create(firmware, PowerSource.PluggedIn);
            bool accepted = await AcceptsAsync(() => operation(port));
            Assert.True(firmware.Writes.Any(write => write.Class == commandClass && write.Id == commandId),
                $"{commandClass:X2}/{commandId:X2} was not submitted.");
            return accepted ? Status : Echo;
        }

        bool custom = capabilities.CustomPerformance is not null;
        return new JsonObject
        {
            ["selector"] = await ProbeAsync(true, 0x0D, 0x02,
                new Firmware { Mode = other == PerformancePreset.Balanced ? [4, 4] : [0, 0] },
                port => port.SetPerformanceAsync(other, CancellationToken.None)),
            ["customLevel"] = await ProbeAsync(custom, 0x0D, 0x07, new Firmware { Mode = [4, 4] },
                port => port.SetCustomPerformanceAsync(
                    new(CustomPerformanceLevel.Medium, CustomPerformanceLevel.Low), CancellationToken.None)),
            ["maximumFans"] = await ProbeAsync(
                capabilities.CustomPerformance?.SupportsMaximumFans == true, 0x07, 0x0F, new Firmware { Mode = [4, 4] },
                port => port.SetCustomPerformanceAsync(
                    new(CustomPerformanceLevel.Low, CustomPerformanceLevel.Low) { MaximumFans = true },
                    CancellationToken.None)),
            ["fanTarget"] = await ProbeAsync(capabilities.FanSpeedRange is not null, 0x0D, 0x01, new Firmware(),
                port => port.SetFanControlAsync(
                    FanSettings(FanMode.Fixed, capabilities.FanSpeedRange!.MinimumRpm), CancellationToken.None)),
            ["chargeLimit"] = await ProbeAsync(capabilities.ChargeLimits.Count > 0, 0x07, 0x12, new Firmware(),
                port => port.SetChargeLimitAsync(70, CancellationToken.None)),
            ["temporaryFullCharge"] = await ProbeAsync(capabilities.SupportsTemporaryFullCharge, 0x07, 0x0F,
                new Firmware { Battery = 0xC6 },
                port => port.SetTemporaryFullChargeAsync(true, CancellationToken.None)),
            ["startupAnimation"] = await ProbeAsync(
                capabilities.OneShotLaptopControls.Contains(OneShotLaptopControl.StartupAnimation), 0x0F, 0x18,
                new Firmware(),
                port => port.ApplyOneShotLaptopControlAsync(
                    new(OneShotLaptopControl.StartupAnimation, Enabled: false), CancellationToken.None)),
        };
    }

    // The range one 0D/83 reply admits in Balanced: minimum, default and maximum
    // are raw hundreds of RPM. Models without a metadata read have no entry.
    private static async Task<JsonNode?> RecordFanMetadataAsync(
        ExperimentalBladeModel model, DeviceCapabilities capabilities)
    {
        if (!ExperimentalBladePort.UsesDynamicExperimentalFanRange(model))
        {
            return null;
        }
        FanSpeedRange outer = Assert.IsType<FanSpeedRange>(capabilities.FanSpeedRange);
        int low = outer.MinimumRpm / 100, high = outer.MaximumRpm / 100;
        var cases = new JsonArray();
        foreach ((int First, int Minimum, int Default, int Maximum) raw in new[]
        {
            (0, low, low, high),
            (0, 1, 1, 255),
            (0, low + 2, low + 3, high - 1),
            (0, low, high + 1, high + 1),
            (1, low, low, high),
            (0, 0, low, high),
            (0, low + 1, low, high),
            (0, low, high, high - 1),
            (0, 1, 1, low - 1),
            (0, high + 1, high + 1, high + 2),
        })
        {
            var firmware = new Firmware { MetadataHeader = (byte)raw.First };
            (firmware.MinimumRaw, firmware.DefaultRaw, firmware.MaximumRaw) =
                ((byte)raw.Minimum, (byte)raw.Default, (byte)raw.Maximum);
            var policy = new ExperimentalFeaturesPolicy(model);
            await using ExperimentalBladePort port = CreateExperimental(model, firmware, PowerSource.PluggedIn, policy);
            // A curve starts at the freshly bounded maximum, so any admitted
            // range completes. The policy keeps the range that reply produced.
            bool applied = await AttemptAsync(firmware, () => port.SetFanControlAsync(
                FanSettings(FanMode.ManualCurve), CancellationToken.None));
            string result = applied
                ? Range(policy.ConfirmedFanRanges[PerformancePreset.Balanced]) : "Rejected";
            cases.Add((JsonNode)$"{raw.First}/{raw.Minimum}/{raw.Default}/{raw.Maximum}={result}");
        }
        return cases;
    }

    // The Service decides some battery requests before the port of the two
    // validated models sees them: it drops a request already in effect
    // (BatteryOperationPlanner), refuses a charge-limit change while temporary
    // full charge is active or unread, and starts that charge only over a limit
    // and off battery (ServiceControlRuntime). Their rows hold what the port
    // decides. The port of the other models repeats every one of these rules.
    // For all of them the Service also refuses to cancel temporary full charge
    // without an enabled limit. The port would, so that one case is left out.
    private static async Task RecordPowerAsync(JsonObject row, PortFactory create, DeviceCapabilities capabilities,
        bool sourceReviewed)
    {
        if (capabilities.ChargeLimits.Count == 0)
        {
            row["chargeLimit"] = null;
        }
        else
        {
            async Task<byte> WriteAsync(byte baseline, Func<IProductionBatteryPort, Task> operation)
            {
                var firmware = new Firmware { Battery = baseline };
                await using IProductionBatteryPort port = create(firmware, PowerSource.PluggedIn);
                await operation(port);
                return Assert.Single(firmware.Writes, write => write is { Class: 0x07, Id: 0x12 }).Arguments[0];
            }
            async Task<string> ReadAsync(byte raw)
            {
                await using IProductionBatteryPort port = create(new Firmware { Battery = raw }, PowerSource.PluggedIn);
                try
                {
                    ConfirmedBatteryState state = await port.QueryProtectionAsync(CancellationToken.None);
                    return state.ProtectionEnabled ? $"{state.ChargeLimitPercent}" : "Off";
                }
                catch (Exception exception) when (exception is IOException or RazerProtocolException)
                {
                    return "Rejected";
                }
            }

            var wires = new List<string>();
            foreach (int limit in capabilities.ChargeLimits.Order())
            {
                byte raw = await WriteAsync(limit == 70 ? (byte)0xCB : (byte)0xC6,
                    port => port.SetChargeLimitAsync(limit, CancellationToken.None));
                wires.Add($"{limit}={raw:X2}");
            }
            var reads = new List<string>();
            foreach (byte raw in new byte[] { 0x00, 0x46, 0x50, 0xB1, 0xB2, 0xB3, 0xC6, 0xD0, 0xD1, 0xD5, 0xE3, 0xE4, 0xE5 })
            {
                reads.Add($"{raw:X2}={await ReadAsync(raw)}");
            }
            row["chargeLimit"] = new JsonObject
            {
                // From an enabled 70 percent baseline, so the retained and the
                // fixed disabled encodings differ.
                ["writes"] = Text(string.Join(' ', wires)),
                ["disable"] = $"{await WriteAsync(0xC6, port => port.SetProtectionOffAsync(CancellationToken.None)):X2}",
                ["reads"] = Text(string.Join(' ', reads)),
                ["independentOfTemporaryFullCharge"] = capabilities.ChargePolicyIndependentOfTemporaryFullCharge,
                // The last one with temporary full charge active.
                ["repeated"] = sourceReviewed ? Text(await ChargeAsync(0xC6, 0x00, limit: 70)
                    + " " + await ChargeAsync(0x50, 0x00, limit: null)
                    + " " + await ChargeAsync(0xC6, 0x04, limit: 70)) : null,
                ["limitByPowerModeControl"] = await RecordByPowerModeControlAsync(
                    flags => ChargeAsync(0xC6, flags, limit: 60), PortDecidesLimit),
                ["disableByPowerModeControl"] = await RecordByPowerModeControlAsync(
                    flags => ChargeAsync(0xC6, flags, limit: null), PortDecidesLimit),
                // The last readable 07/8F, before the reply stops being valid.
                ["limitAfterUnreadable"] = await RecordByPowerModeControlAsync(
                    flags => ChargeAsync(0xC6, 0x10, limit: 60, lastReadable: flags),
                    flags => sourceReviewed && flags is 0x00 or 0x04),
            };

            bool PortDecidesLimit(byte flags) => sourceReviewed || (flags & 0x14) == 0;
            Task<string> ChargeAsync(byte baseline, byte flags, int? limit, byte? lastReadable = null)
            {
                var firmware = new Firmware { Battery = baseline, PowerModeControl = lastReadable ?? flags };
                return OutcomeAsync(create, firmware, PowerSource.PluggedIn, 0x12, async port =>
                {
                    if (lastReadable is not null)
                    {
                        _ = await port.QueryTemporaryFullChargeAsync(CancellationToken.None);
                        firmware.PowerModeControl = flags;
                    }
                    await (limit is { } percent ? port.SetChargeLimitAsync(percent, CancellationToken.None)
                        : port.SetProtectionOffAsync(CancellationToken.None));
                });
            }
        }

        if (!capabilities.SupportsTemporaryFullCharge)
        {
            row["temporaryFullCharge"] = null;
            return;
        }
        // The written byte by requested state, charge policy and power source.
        var charges = new JsonObject();
        foreach (bool enable in new[] { true, false })
        {
            foreach (byte battery in sourceReviewed ? new byte[] { 0xC6, 0x50 } : [0xC6])
            {
                foreach (PowerSource source in Sources)
                {
                    if (!sourceReviewed && enable && source == PowerSource.Battery)
                    {
                        continue;
                    }
                    charges[$"{(enable ? "on" : "off")}/{battery:X2}/{source}"] =
                        await RecordByPowerModeControlAsync(flags => OutcomeAsync(create,
                            new Firmware { Battery = battery, PowerModeControl = flags }, source, 0x0F,
                            port => port.SetTemporaryFullChargeAsync(enable, CancellationToken.None)),
                            flags => sourceReviewed ? enable || battery != 0x50 || flags != 0x04
                                : (flags & 4) != 0 != enable);
                }
            }
        }
        row["temporaryFullCharge"] = charges;
    }

    private static async Task<JsonObject> RecordLightingAsync(ExperimentalBladeModel model)
    {
        bool logo = ExperimentalBladePort.CreateExperimentalLogoModes(model, enabled: true).Count > 0;
        var requests = new Firmware();
        await using (ExperimentalBladePort port = CreateExperimental(model, requests, PowerSource.PluggedIn))
        {
            _ = await port.ReadStateAsync(CancellationToken.None);
            if (logo)
            {
                _ = await port.ReadLogoStateAsync(CancellationToken.None);
            }
            _ = await port.ReadIndependentLightingAsync(CancellationToken.None);
        }

        DeviceCapabilities capabilities = ExperimentalBladePort.CreateCapabilities(model, enabled: true);
        var setters = new JsonObject();
        foreach ((string name, LightingSettings[] variants) in EffectRequests(capabilities.KeyboardLightingLayoutId))
        {
            if (!capabilities.LightingEffects.Contains(variants[0].Effect))
            {
                continue;
            }
            // Off is the one effect with, and only with, no brightness.
            byte[] levels = name == "Off" ? [0] : [1, 60, 100];
            string[] routes = await Task.WhenAll(variants
                .SelectMany(settings => levels.Select(value => settings with { Brightness = value }))
                .Select(settings => RouteEffectAsync(model, settings)));
            setters[name] = Assert.Single(routes.Distinct());
        }

        return new JsonObject
        {
            ["brightnessQuery"] = requests.RequestText(0x03, 0x83),
            ["effectQuery"] = requests.RequestText(0x0F, 0x82),
            ["standardEffectQuery"] = requests.RequestText(0x03, 0x8A),
            ["logoQuery"] = requests.RequestText(0x03, 0x80, region: 4),
            ["vaporChamberQuery"] = requests.RequestText(0x03, 0x80, region: 38),
            ["touchpadIndicatorQuery"] = requests.RequestText(0x00, 0xD9),
            ["effectSetters"] = setters,
            ["frame"] = await RecordFrameAsync(model),
        };
    }

    // Every effect with each of its settings. A name holds the settings that must
    // share one route on every model; breathing colors and wave direction choose
    // the command, so each of those has its own name.
    private static IEnumerable<(string Name, LightingSettings[] Variants)> EffectRequests(string? layoutId)
    {
        const byte brightness = 60;
        LightingDirection[] directions = Enum.GetValues<LightingDirection>();
        StarlightLightingDuration[] stars = Enum.GetValues<StarlightLightingDuration>();
        yield return ("Off", [LightingSettingsFactory.Off()]);
        yield return ("Static", [LightingSettingsFactory.Static(Blue, brightness),
            LightingSettingsFactory.Static(default, brightness)]);
        yield return ("Spectrum", [LightingSettingsFactory.SpectrumCycling(brightness)]);
        yield return ("Breathing/Random", [LightingSettingsFactory.BreathingRandom(brightness)]);
        yield return ("Breathing/Single", [LightingSettingsFactory.BreathingSingle(Blue, brightness)]);
        yield return ("Breathing/Dual", [LightingSettingsFactory.BreathingDual(Blue, Red, brightness)]);
        foreach (LightingDirection direction in directions)
        {
            yield return ($"Wave/{direction}", [LightingSettingsFactory.Wave(direction, brightness)]);
        }
        yield return ("Reactive", [.. Enum.GetValues<ReactiveLightingDuration>()
            .Select(duration => LightingSettingsFactory.Reactive(Blue, brightness, duration))]);
        yield return ("Tidal", [.. directions.SelectMany(direction => new[] { false, true }
            .Select(random => LightingSettingsFactory.Tidal(Blue, Red, random, direction, brightness)))]);
        yield return ("Starlight", [.. stars.SelectMany(duration => new[]
        {
            LightingSettingsFactory.StarlightSingle(Blue, brightness, duration),
            LightingSettingsFactory.StarlightDual(Blue, Red, brightness, duration),
            LightingSettingsFactory.StarlightRandom(brightness, duration),
        })]);
        yield return ("Wheel", [.. Enum.GetValues<LightingRotationDirection>()
            .Select(direction => LightingSettingsFactory.Wheel(direction, brightness))]);
        yield return ("Ripple", [LightingSettingsFactory.Ripple(Blue, brightness)]);
        yield return ("AmbientAwareness", [.. Enum.GetValues<AmbientAwarenessRegion>()
            .Select(region => LightingSettingsFactory.AmbientAwareness(region, brightness))]);
        yield return ("AudioMeter", [LightingSettingsFactory.AudioMeter(1, brightness),
            LightingSettingsFactory.AudioMeter(4, brightness)]);
        yield return ("Fire", [LightingSettingsFactory.Fire(brightness)]);
        if (layoutId is not null)
        {
            int slots = layoutId == KeyboardLightingLayoutIds.Rz09_0529
                ? Rz090529KeyboardLightingLayout.SlotCount : AmbientLightingFrame.SlotCount;
            string timeline = KeyboardLightingSequenceCodec.Encode([new(100, new RgbColor[slots])], layoutId);
            yield return ("Sequence", [.. new[] { false, true }
                .Select(loop => LightingSettingsFactory.Sequence(layoutId, timeline, loop, brightness))]);
        }
    }

    // The commands one effect request sends, "HostFrames" when the host renders
    // it, or "Refused" when the model does not offer that setting.
    private static async Task<string> RouteEffectAsync(ExperimentalBladeModel model, LightingSettings settings)
    {
        // Start from an effect the request differs from, so a setter is due.
        var firmware = new Firmware { Effect = settings.Effect == LightingEffect.Spectrum ? (byte)2 : (byte)3 };
        await using ExperimentalBladePort port = CreateExperimental(model, firmware, PowerSource.PluggedIn);
        if (port.RequiresLightingRendererOwnership(settings) && settings.Effect != LightingEffect.Static)
        {
            return "HostFrames";
        }
        if (!await AttemptAsync(firmware, () => port.SetLightingAsync(settings, CancellationToken.None)))
        {
            return "Refused";
        }
        return string.Join(' ', firmware.Writes
            .Where(write => write is { Class: 0x0F } or { Class: 0x03, Id: 0x0A or 0x0B })
            .Select(write => $"{write.Class:X2}{write.Id:X2}").Distinct());
    }

    // The volatile keyboard frame: rows, row payload bytes, whether each row uses
    // the fixed vendor transaction, and the setter that selects the frame.
    private static async Task<JsonNode?> RecordFrameAsync(ExperimentalBladeModel model)
    {
        if (!ExperimentalBladePort.SupportsExperimentalUniformFrames(model, enabled: true))
        {
            return null;
        }
        var firmware = new Firmware();
        await using ExperimentalBladePort port = CreateExperimental(model, firmware, PowerSource.PluggedIn);
        await port.SetLightingAsync(
            LightingSettingsFactory.AmbientAwareness(AmbientAwarenessRegion.Top, 100), CancellationToken.None);
        await port.PushUniformLightingFrameAsync(new UniformLightingFrame(Red), CancellationToken.None);
        Write[] rows = firmware.Writes.Where(write => write.Arguments.Length > 16).ToArray();
        // Payload byte 3 is the last addressed column.
        string[] geometry = rows.GroupBy(row => (row.Class, row.Id, row.Arguments.Length, row.Arguments[3],
                Fixed: row.Transaction == 0xFF))
            .Select(group => $"{group.Key.Class:X2}{group.Key.Id:X2}:{group.Count()}x{group.Key.Item4 + 1}/{group.Key.Length}"
                + (group.Key.Fixed ? "/FF" : string.Empty)).ToArray();
        string[] selections = firmware.Writes.Where(write => write.Arguments.Length <= 16
                && write is { Class: 0x0F, Id: 0x02 } or { Class: 0x03, Id: 0x0A, Arguments: [5, ..] })
            .Select(write => $"{write.Class:X2}{write.Id:X2}[{Convert.ToHexString(write.Arguments)}]").Distinct().ToArray();
        return new JsonArray([.. geometry.Concat(selections).Select(value => (JsonNode)value)]);
    }

    private static JsonArray RecordFanStop(string model, ushort productId, string productName) => new(
        [.. FanStopModelContract.ForProfile(model, productId, productName).Select(contract => (JsonNode)
            ($"{contract.FirmwareIdentity};EC={contract.EcVersion};SSID={(contract.BoardSsid is { } ssid ? Hex(ssid) : "-")};"
                + $"Validated={contract.PhysicallyValidated};Contract={contract.ContractSha256.ToLowerInvariant()}"))]);

    private static async Task<Firmware> SetPresetAsync(PortFactory create, PerformancePreset preset, PowerSource source)
    {
        // Start in another confirmed preset so the port has to submit.
        var firmware = new Firmware();
        if (preset == PerformancePreset.Balanced)
        {
            firmware.Mode = [4, 4];
            var probe = new Firmware { Mode = [4, 4] };
            await using IProductionBatteryPort reader = create(probe, source);
            if (await QueryStateAsync(reader) is null)
            {
                firmware.Mode = [1, 1];
            }
        }
        await using IProductionBatteryPort port = create(firmware, source);
        bool applied = await AttemptAsync(firmware, () => preset == PerformancePreset.Custom
            ? port.SetCustomPerformanceAsync(new(CustomPerformanceLevel.Low, CustomPerformanceLevel.Low),
                CancellationToken.None)
            : port.SetPerformanceAsync(preset, CancellationToken.None));
        Assert.Equal(applied, firmware.Writes.Count > 0);
        return firmware;
    }

    private static async Task<string> DecodeAsync(PortFactory create, PowerSource source,
        byte firstMode, byte firstFlag, byte secondMode, byte secondFlag, bool foreignProfile = false)
    {
        var firmware = new Firmware
        {
            Mode = [firstMode, secondMode],
            Fan = [firstFlag, secondFlag],
            ForeignSelectorProfile = foreignProfile,
        };
        await using IProductionBatteryPort port = create(firmware, source);
        if (await QueryStateAsync(port) is not { } state)
        {
            return "Rejected";
        }
        return $"{(state.HyperBoostActive ? "HyperBoost" : state.Performance?.ToString() ?? "Unreported")}/{state.Fans}";
    }

    private static async Task<ProductionPerformanceFanState?> QueryStateAsync(IProductionBatteryPort port)
    {
        try
        {
            return await port.QueryPerformanceFanStateAsync(CancellationToken.None);
        }
        catch (Exception exception) when (exception is IOException or RazerProtocolException)
        {
            return null;
        }
    }

    // Only a refusal before any submission counts as "not admitted". Anything
    // else means the firmware model is wrong, not the port.
    private static async Task<bool> AttemptAsync(Firmware firmware, Func<Task> operation)
    {
        try
        {
            await operation();
            return true;
        }
        catch (Exception exception) when (firmware.Writes.Count == 0
            && exception is CapabilityUnavailableException or ArgumentOutOfRangeException
                or BladeWriteException { SubmissionState: WriteSubmissionState.KnownNotApplied })
        {
            return false;
        }
    }

    private static async Task<bool> AcceptsAsync(Func<Task> operation)
    {
        try
        {
            await operation();
            return true;
        }
        catch (BladeWriteException exception) when (exception.SubmissionState == WriteSubmissionState.Indeterminate)
        {
            return false;
        }
    }

    private static ExperimentalBladePort CreateExperimental(ExperimentalBladeModel model, Firmware firmware,
        PowerSource source, ExperimentalFeaturesPolicy? policy = null)
    {
        firmware.Source = source;
        return new(firmware, new ValidationRunContext(), model, policy ?? new ExperimentalFeaturesPolicy(model),
            static () => true, () => source, static (_, _) => Task.CompletedTask);
    }

    // Capability members in wire order without their empty defaults. Sets are
    // sorted, because the managed sets have no order.
    private static JsonObject Project(DeviceCapabilities capabilities) =>
        (JsonObject)(Compact(JsonSerializer.SerializeToNode(capabilities, CapabilityOptions)) ?? new JsonObject());

    private static JsonNode? Compact(JsonNode? node)
    {
        switch (node)
        {
            case JsonArray array:
                JsonNode[] items = array.Select(Compact).OfType<JsonNode>().ToArray();
                return items.Length == 0 ? null
                    : items.All(item => item is JsonValue)
                        ? new JsonArray([.. items.OrderBy(item => item.GetValueKind() == JsonValueKind.Number
                            ? item.GetValue<double>() : 0).ThenBy(item => item.ToString(), StringComparer.Ordinal)
                            .Select(item => item.DeepClone())])
                        : new JsonArray([.. items.Select(item => item.DeepClone())]);
            case JsonObject value when value.ContainsKey("minimumRpm"):
                return $"{value["minimumRpm"]}..{value["maximumRpm"]}/{value["stepRpm"]}";
            case JsonObject value when value.ContainsKey("minimum") && value.ContainsKey("step"):
                return $"{value["minimum"]}..{value["maximum"]}/{value["step"]?.ToString() ?? "-"}";
            case JsonObject value when value.ContainsKey("cpu") && value.ContainsKey("gpu"):
                return $"{value["cpu"]}/{value["gpu"]}";
            case JsonObject value:
                var kept = new JsonObject();
                foreach ((string key, JsonNode? member) in value)
                {
                    // Two members that say nothing: a computed check and an empty set.
                    if (key == "isWellFormed" || key == "writableSpecialKeySlots" && (string?)member == "None")
                    {
                        continue;
                    }
                    if (Compact(member) is { } compact)
                    {
                        kept[key] = compact.DeepClone();
                    }
                }
                return kept.Count == 0 ? null : kept;
            case JsonValue value when value.GetValueKind() == JsonValueKind.False:
                return null;
            default:
                return node;
        }
    }

    // One fact per line, so a changed fact is one changed line in review.
    private static string Render(JsonArray models)
    {
        var text = new StringBuilder("{\n  \"schemaVersion\": 1,\n  \"models\": [\n");
        for (int index = 0; index < models.Count; index++)
        {
            text.Append("    {\n");
            AppendMembers(text, (JsonObject)models[index]!, "      ");
            text.Append(index + 1 < models.Count ? "    },\n" : "    }\n");
        }
        return text.Append("  ]\n}\n").ToString();

        static void AppendMembers(StringBuilder text, JsonObject value, string indent)
        {
            int remaining = value.Count;
            foreach ((string key, JsonNode? member) in value)
            {
                text.Append(CultureInfo.InvariantCulture, $"{indent}\"{key}\": ");
                if (member is JsonObject nested && indent.Length < 8 && nested.Count > 0)
                {
                    text.Append("{\n");
                    AppendMembers(text, nested, indent + "  ");
                    text.Append(indent).Append('}');
                }
                else
                {
                    text.Append(member?.ToJsonString() ?? "null");
                }
                text.Append(--remaining > 0 ? ",\n" : "\n");
            }
        }
    }

    private static FanControlSettings FanSettings(FanMode mode, int rpm = FanControlSettings.MinimumSpeedRpm) =>
        new(mode, rpm, FanControlSettings.Default.ManualCurve);

    private static string Hex(int value) => $"0x{value:X4}";
    private static string Range(FanSpeedRange value) => $"{value.MinimumRpm}..{value.MaximumRpm}/{value.StepRpm}";
    private static JsonNode? Text(string value) => value.Length == 0 ? null : JsonValue.Create(value);

    private static string FindRepositoryRoot()
    {
        string? directory = AppContext.BaseDirectory;
        while (directory is not null && !File.Exists(Path.Combine(directory, "OpenBlade.slnx")))
        {
            directory = Directory.GetParent(directory)?.FullName;
        }
        return directory ?? throw new DirectoryNotFoundException("Could not find OpenBlade.slnx.");
    }

    private delegate IProductionBatteryPort PortFactory(Firmware firmware, PowerSource source);

    // The two physically validated models use another managed port with a pinned
    // command catalog. Their capabilities come from the real compositions.
    private sealed record ValidatedModel(string ModelNumber, string ProductName, HidHandleIdentity Handle,
        DeviceCapabilities Capabilities, DeviceCapabilities Lighting, byte[] LogoQuery, PortFactory Create)
    {
        internal static ValidatedModel Rz090581()
        {
            ExpectedHostIdentity host = WindowsHostIdentitySource.ProductionIdentity;
            DeviceCapabilities capabilities = ProductionBatteryFactory.CreateWindowsComposedFor(new(
                new HostIdentityEvidence(host.Manufacturer, host.ProductName, Sku: null, BiosVersion: null),
                Failure: null, HostFirmwareCompatibility.ModelScoped), static () => PowerSource.PluggedIn).Capabilities;
            DeviceCommandCatalog catalog = CapturedFixtureFile.LoadCatalog(
                Assert.NotNull(ProductionFixtureSource.Read()), TrustedFixtureHashRegistry.Production);
            return new("RZ09-0581", host.ProductName, WindowsRazerHidEvidenceEvaluator.ProductionExactIdentity,
                capabilities, ProductionLightingPort.CreateCapabilities(admitted: true),
                LogoLightingProtocol.QueryArguments(), (firmware, source) =>
                {
                    firmware.Source = source;
                    return new ProductionBatteryPort(firmware, catalog, ProductionBatteryReadEvidence.Rz090581ModelScoped,
                        new ValidationRunContext(), TimeSpan.FromSeconds(1), capabilities.FanSpeedRange,
                        admittedAdapterPowerStates: AdapterPowerProtocol.SynapseAdapterStates,
                        supportsDirectManualFanTransitions: capabilities.SupportsDirectManualFanTransitions,
                        capturePowerSource: () => source,
                        supportsOrdinaryThermalControlOnUnclassifiedExternalPower:
                            capabilities.SupportsOrdinaryThermalControlOnUnclassifiedExternalPower);
                });
        }

        internal static ValidatedModel Rz090528()
        {
            IProductionBatteryPortFactory composed = BatteryValidationFactory.CreateWindowsRz090528ProductionBattery(
                compatibilityPolicy: null, capturePowerSource: static () => PowerSource.PluggedIn);
            AdmittedServiceModel admitted = BatteryValidationFactory.AdmittedServiceModels
                .Single(model => model.HostIdentity == WindowsHostIdentitySource.Rz090528Identity);
            return new("RZ09-0528", admitted.HostIdentity.ProductName, admitted.HandleIdentity,
                composed.Capabilities, Rz090528BrightnessLightingPort.CreateCapabilities(
                    staticEffectAdmitted: true, spectrumEffectAdmitted: true, allSynapseEffectsAdmitted: true),
                LogoLightingProtocol.QueryArguments(Rz090528BrightnessLightingPort.LogoStorageSelector),
                (firmware, source) =>
                {
                    firmware.Source = source;
                    IProductionBatteryPortFactory factory =
                        BatteryValidationFactory.CreateWindowsRz090528ProductionBattery(compatibilityPolicy: null,
                            createActorFactory: _ => new FirmwareActorFactory(firmware),
                            capturePowerSource: () => source);
                    return factory.OpenAsync(CancellationToken.None).GetAwaiter().GetResult().Value
                        ?? throw new InvalidOperationException("The in-memory session did not open.");
                });
        }
    }

    private sealed class FirmwareActorFactory(Firmware firmware) : IValidationActorFactory
    {
        public ValueTask<HidSessionResult<ValidationActor>> OpenAsync(ValidationRunContext context) =>
            ValueTask.FromResult(new HidSessionResult<ValidationActor>(new ValidationActor(firmware,
                new BatteryCommandClient(firmware, TimeSpan.FromSeconds(1))), null));
    }

    private readonly record struct Write(byte Class, byte Id, byte[] Arguments, byte Transaction);

    // Just enough firmware to answer each reviewed getter and store each setter.
    private sealed class Firmware : IRazerCommandSession, IRazerSetFeatureCommandSession
    {
        private readonly Dictionary<(byte Class, byte Id), List<byte[]>> requests = [];
        private byte[] effect = [1, 5, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        private byte[] vaporChamber = [0, 38, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        private byte[] standardEffect = [0, 0, 0, 0, 0];
        private byte brightness = 0x40;
        private byte startupDisabled;

        internal byte[] Mode { get; set; } = [0, 0];
        internal byte[] Fan { get; set; } = [0, 0];
        internal byte[] Levels { get; set; } = [0, 0];
        internal byte[] Targets { get; } = [45, 45];
        internal byte Effect { init => effect[2] = value; }
        internal byte Battery { get; set; } = 0xD0;
        internal byte PowerModeControl { get; set; }
        internal byte MetadataHeader { get; set; }
        internal byte MinimumRaw { get; set; } = 1;
        internal byte DefaultRaw { get; set; } = 1;
        internal byte MaximumRaw { get; set; } = 255;
        internal bool ForeignSelectorProfile { get; set; }
        internal PowerSource Source { get; set; }
        internal (byte Class, byte Id)? StatusOnly { get; set; }
        internal List<Write> Writes { get; } = [];
        internal List<byte> Transactions { get; } = [];

        public RazerCommandSessionDisposition Disposition => RazerCommandSessionDisposition.Healthy;

        internal int? RequestProfile(byte commandClass, byte commandId) =>
            requests.TryGetValue((commandClass, commandId), out List<byte[]>? sent)
                ? Assert.Single(sent.Select(arguments => (int)arguments[0]).Distinct()) : null;

        internal string? RequestText(byte commandClass, byte commandId, byte? region = null) =>
            requests.TryGetValue((commandClass, commandId), out List<byte[]>? sent)
                ? sent.Where(arguments => region is null || arguments[1] == region)
                    .Select(Convert.ToHexString).Distinct().SingleOrDefault() : null;

        public Task<HidSessionResult<ReadOnlyMemory<byte>>> ExecuteAsync(RazerCommandSpec command,
            Func<TransactionIdAssignment> assignTransactionId, TimeSpan exchangeTimeout,
            CancellationToken cancellationToken)
        {
            if (command.SubmissionAllowed?.Invoke() == false)
            {
                return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(default,
                    HidSessionFailureKind.IdentityBlocked)
                {
                    Diagnostic = new(HidSessionFailurePhase.Guard, HidSessionFailureKind.IdentityBlocked, null, null),
                });
            }
            TransactionIdAssignment assignment = assignTransactionId();
            if (assignment.Failure is { } failure)
            {
                return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(default, failure));
            }
            byte transaction = assignment.TransactionId;
            Transactions.Add(transaction);
            byte[] arguments = command.Arguments.ToArray();
            (byte Class, byte Id) key = (command.ClassId, command.CommandId);
            byte[] reply;
            if ((command.CommandId & 0x80) != 0)
            {
                if (!requests.TryGetValue(key, out List<byte[]>? sent))
                {
                    requests[key] = sent = [];
                }
                sent.Add(arguments);
                reply = Read(key, arguments);
            }
            else
            {
                Writes.Add(new(key.Class, key.Id, arguments, transaction));
                Store(key, arguments);
                reply = StatusOnly == key ? [] : arguments;
            }
            return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(reply, null)
            {
                // As the real session marks every completed adapter reply.
                UnclassifiedAdapterResponseAvailable = OrdinaryThermalPowerAdmission.IsAdapterQuery(command),
            });
        }

        public Task<HidSessionResult<ReadOnlyMemory<byte>>> SubmitAsync(RazerCommandSpec command,
            Func<TransactionIdAssignment> assignTransactionId, TimeSpan exchangeTimeout,
            CancellationToken cancellationToken) =>
            ExecuteAsync(command, assignTransactionId, exchangeTimeout, cancellationToken);

        public async Task<HidSessionResult<ReadOnlyMemory<byte>>> SubmitBatchAsync(
            IReadOnlyList<RazerCommandSpec> commands, Func<TransactionIdAssignment> assignTransactionId,
            TimeSpan exchangeTimeout, CancellationToken cancellationToken)
        {
            HidSessionResult<ReadOnlyMemory<byte>> result = default!;
            foreach (RazerCommandSpec command in commands)
            {
                result = await ExecuteAsync(command, assignTransactionId, exchangeTimeout, cancellationToken);
                Assert.Null(result.Failure);
            }
            return result;
        }

        public ValueTask DisposeAsync() => ValueTask.CompletedTask;

        private byte[] Read((byte Class, byte Id) key, byte[] arguments) => key switch
        {
            (0x0D, 0x82) => [(byte)(arguments[0] ^ (ForeignSelectorProfile ? 1 : 0)), arguments[1],
                Mode[arguments[1] - 1], Fan[arguments[1] - 1]],
            (0x0D, 0x87) => [arguments[0], arguments[1], Levels[arguments[1] - 1]],
            (0x0D, 0x81) => [arguments[0], arguments[1], Targets[arguments[1] - 1]],
            (0x0D, 0x83) => [MetadataHeader, 0, 0, 0, 0, 0, MinimumRaw, 0, DefaultRaw, 0, MaximumRaw, 0],
            (0x07, 0x92) => [Battery],
            (0x07, 0x8F) => [PowerModeControl],
            (0x07, 0x8C) => Source switch
            {
                PowerSource.Battery => [0x00, 0x11],
                PowerSource.UsbC => [0x07, 0x11],
                PowerSource.ExternalUnknown => [0x10, 0x10],
                _ => [0x11, 0x11],
            },
            (0x0F, 0x98) => arguments.Length == 1 ? [startupDisabled] : [arguments[0], startupDisabled],
            (0x0F, 0x82) => arguments[1] == 38 ? vaporChamber
                : [arguments[0], 5, .. effect.AsSpan(2, arguments.Length - 2)],
            (0x03, 0x83) => [arguments[0], arguments[1], brightness],
            (0x03, 0x8A) => standardEffect,
            (0x03, 0x80 or 0x82) or (0x00, 0xD9) => [arguments[0], arguments[1], 0],
            _ => throw new InvalidOperationException($"Unexpected query {key.Class:X2}/{key.Id:X2}."),
        };

        private void Store((byte Class, byte Id) key, byte[] arguments)
        {
            switch (key)
            {
                case (0x0D, 0x02):
                    Mode[arguments[1] - 1] = arguments[2];
                    Fan[arguments[1] - 1] = arguments[3];
                    break;
                case (0x0D, 0x07):
                    Levels[arguments[1] - 1] = arguments[2];
                    break;
                case (0x0D, 0x01):
                    Targets[arguments[1] - 1] = arguments[2];
                    break;
                case (0x07, 0x12):
                    Battery = arguments[0];
                    break;
                case (0x07, 0x0F):
                    PowerModeControl = arguments[0];
                    break;
                case (0x0F, 0x18):
                    startupDisabled = arguments[1];
                    break;
                case (0x03, 0x03):
                    brightness = arguments[2];
                    break;
                case (0x0F, 0x02):
                    byte[] record = new byte[12];
                    arguments.CopyTo(record, 0);
                    if (record[2] == 4)
                    {
                        // The reviewed MCU getter reports the fixed Wave speed.
                        record[4] = (byte)(record[0] == 0 ? 40 : 0);
                    }
                    if (record[1] == 38)
                    {
                        vaporChamber = record;
                    }
                    else
                    {
                        effect = record;
                    }
                    break;
                case (0x03, 0x0A):
                    effect = arguments switch
                    {
                        [4] => [0, 5, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                        [1, byte direction] => [0, 5, 4, direction, 40, 0, 0, 0, 0, 0, 0, 0],
                        [3, 3] => [0, 5, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                        [3, 1, byte red, byte green, byte blue] => [0, 5, 2, 0, 0, 1, red, green, blue, 0, 0, 0],
                        [3, 2, .. { Length: 6 } colors] => [0, 5, 2, 0, 0, 2, .. colors],
                        [6, byte red, byte green, byte blue] => [0, 5, 1, 0, 0, 1, red, green, blue, 0, 0, 0],
                        [0] => [0, 5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                        _ => effect,
                    };
                    if (arguments is [6, byte r, byte g, byte b])
                    {
                        standardEffect = [6, r, g, b, 0];
                    }
                    else if (arguments is [3, 1, _, _, _])
                    {
                        standardEffect = arguments;
                    }
                    break;
                case (0x03, 0x0B or 0x02 or 0x00) or (0x0F, 0x03):
                    break;
                default:
                    throw new InvalidOperationException($"Unexpected setter {key.Class:X2}/{key.Id:X2}.");
            }
        }
    }
}
