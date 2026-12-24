using System.Runtime.InteropServices;
using System.Security.Principal;
using System.Text;
using System.Text.Json.Nodes;
using Microsoft.Win32;
using OpenBlade.Contracts;
using OpenBlade.NativeCustody;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// The status members managed publishes about its own observation, pinned for
// the native Service: firmwareCompatibility per BIOS version of the exact
// model, observationReason and externalPowerPresent across failed probes,
// failed reads and the 15-second adapter classification, what becomes of
// temporary choices made while that classification is retained, and the subsystems
// unconfirmedWrites names for each kind of write a native Service may have
// left unconfirmed. The native tests in `service_status/observation.rs` and
// `readiness_tests/power_class.rs` replay the same file.
public sealed partial class ServiceControlRuntimeTests
{
    private const string NativeStatusObservationVectors = "status-observation-vectors.json";

    private const string NativeStatusObservationComment =
        "Recorded from managed by ServiceControlRuntimeTests.NativeStatusObservationVectors; regenerate with OPENBLADE_REGENERATE_NATIVE_PROFILE_VECTORS. "
        + "firmware is firmwareCompatibility for an exact Blade 16 - RZ09-0581 host per BIOSVersion, null when the value is missing. "
        + "sequences lists consecutive steps of one runtime on Windows AC: classify is one periodic adapter classification reading adapter (an AdapterPowerState per sample, the last repeated), probe an observation whose device probe misses, read one whose device read fails and observe one that succeeds. "
        + "setters counts the hardware writes the step made and inactiveExternalPowerPresent is the member another session is shown. "
        + "overrides lists the same for temporary choices: choose sets a temporary preset, fan mode and lighting effect at once, battery and external are Windows power changes, and performance, fan and lighting are the choices in effect after the step, null once they lapsed. A runtime starts on a classified full adapter unless started is 3. "
        + "unconfirmed lists the subsystems held after a native handback of family, null when its record is unreadable.";

    [Fact]
    public async Task NativeStatusObservationVectors_MatchManaged()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeProfileVectors);
        string source = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, NativeStatusObservationVectors)
            : Path.Combine(output, NativeStatusObservationVectors);
        var observed = new JsonObject
        {
            ["comment"] = NativeStatusObservationComment,
            ["firmware"] = ObserveNativeFirmwareCompatibility(),
            ["sequences"] = await ObserveNativeObservationSequencesAsync(),
            ["overrides"] = await ObserveNativeRetainedOverridesAsync(),
            ["unconfirmed"] = await ObserveNativeUnconfirmedWritesAsync(),
        };
        if (!string.IsNullOrEmpty(output))
        {
            // One row per line keeps the shared file reviewable in a diff.
            static string Rows(JsonNode? rows) =>
                "[\n" + string.Join(",\n", rows!.AsArray().Select(row => row!.ToJsonString())) + "\n]";
            var text = new StringBuilder("{\n\"comment\":")
                .Append(JsonValue.Create(NativeStatusObservationComment).ToJsonString())
                .Append(",\n\"firmware\":").Append(Rows(observed["firmware"]))
                .Append(",\n\"sequences\":").Append(Rows(observed["sequences"]))
                .Append(",\n\"overrides\":").Append(Rows(observed["overrides"]))
                .Append(",\n\"unconfirmed\":").Append(Rows(observed["unconfirmed"]))
                .Append("\n}\n");
            File.WriteAllText(source, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        JsonNode recorded = JsonNode.Parse(File.ReadAllText(source))!;
        Assert.True(JsonNode.DeepEquals(recorded, observed), observed.ToJsonString());
    }

    private static JsonArray ObserveNativeFirmwareCompatibility()
    {
        var rows = new JsonArray();
        foreach (string? bios in new[] { "3.01", "4.00", "4.01", "3.00", "4.02", "4.1", " 4.01", "4.01 ", "2.02", null })
        {
            HostIdentityReadResult result = new WindowsHostIdentitySource(
                new ExactHostRegistry(bios), new ExactHostPlatform()).ReadExactIdentity();
            Assert.NotNull(result.Evidence);
            rows.Add(new JsonObject
            {
                ["bios"] = bios,
                ["compatibility"] = (int)Enum.Parse<FirmwareCompatibilityStatus>(result.FirmwareCompatibility.ToString()),
            });
        }
        return rows;
    }

    private async Task<JsonArray> ObserveNativeObservationSequencesAsync()
    {
        async Task<JsonObject> Sequence(string name, params (string Step, AdapterPowerState[] Adapter)[] steps)
        {
            TestContext context = CreateWritableContext();
            context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
            context.Telemetry.Current = CreateTelemetry(PowerSource.ExternalUnknown);
            await context.Runtime.ObserveAsync(CancellationToken.None);
            ProfileSet profiles = context.Runtime.GetStatus().Profiles;
            Assert.Equal(ControlOperationStatus.Stored, (await context.Runtime.UpdateProfilesAsync(
                profiles with { UsbC = profiles.UsbC with { Performance = PerformancePreset.Silent } },
                CancellationToken.None)).Status);
            var handler = new ControlRequestHandler(context.Runtime, new RecoveryArchiveProvider(),
                NullServiceShutdownSignal.Instance, new RecoverySessionAuthority());
            var inactive = new ServiceClientContext(
                new SecurityIdentifier(HandbackSid), 99, false, ServiceClientLogonKind.Interactive);
            var observed = new JsonArray();
            foreach ((string step, AdapterPowerState[] adapter) in steps)
            {
                foreach (AdapterPowerState sample in adapter.SkipLast(1))
                {
                    context.Device.AdapterPowerStates.Enqueue(sample);
                }
                if (adapter.Length > 0) { context.Device.AdapterPowerState = adapter[^1]; }
                context.Provider.Available = step != "probe";
                context.Device.ReadStateFailure = step == "read" ? new IOException("Injected read failure.") : null;
                int setters = context.Device.TotalSetterCalls;
                await (step == "classify"
                    ? context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None)
                    : context.Runtime.ObserveAsync(CancellationToken.None));
                ServiceStatusSnapshot status = context.Runtime.GetStatus();
                observed.Add(new JsonObject
                {
                    ["step"] = step,
                    ["adapter"] = new JsonArray([.. adapter.Select(sample => JsonValue.Create((int)sample))]),
                    ["deviceVerified"] = status.DeviceVerified,
                    ["writesBlocked"] = status.WritesBlocked,
                    ["activePowerSource"] = (int)status.ActivePowerSource,
                    ["observationReason"] = (int)status.ObservationReason,
                    ["externalPowerPresent"] = status.ExternalPowerPresent,
                    ["inactiveExternalPowerPresent"] =
                        handler.ProjectStatus(status, inactive).ExternalPowerPresent,
                    ["desiredPerformance"] = (int)status.DesiredState.Performance.Value,
                    ["setters"] = context.Device.TotalSetterCalls - setters,
                });
            }
            return new JsonObject { ["sequence"] = name, ["steps"] = observed };
        }

        AdapterPowerState[] none = [];
        AdapterPowerState[] full = [AdapterPowerState.FullPower280W];
        AdapterPowerState[] unknown = [AdapterPowerState.Unknown];
        AdapterPowerState[] usbC = [AdapterPowerState.UsbCPower100W];
        return
        [
            await Sequence("an unclassified adapter keeps the source it had",
                ("classify", full), ("classify", unknown), ("classify", unknown), ("classify", full)),
            await Sequence("conflicting samples classify nothing",
                ("classify", full), ("classify", [AdapterPowerState.FullPower280W, AdapterPowerState.UsbCPower100W]), ("classify", full)),
            await Sequence("a swapped adapter applies its profile once",
                ("classify", full), ("classify", usbC), ("classify", usbC), ("classify", unknown)),
            await Sequence("failed probes", ("probe", none), ("probe", none), ("probe", none), ("observe", none)),
            await Sequence("failed reads", ("read", none), ("read", none), ("read", none), ("observe", none)),
            await Sequence("a failed read outranks the unclassified adapter",
                ("classify", unknown), ("read", none), ("observe", none), ("classify", full)),
        ];
    }

    private async Task<JsonArray> ObserveNativeRetainedOverridesAsync()
    {
        const OverrideLifetime temporary = OverrideLifetime.UntilPowerSourceChange;

        async Task<JsonObject> Sequence(string name, PowerSource started, params (string Step, AdapterPowerState Adapter)[] steps)
        {
            TestContext context = CreateWritableContext(initialPowerSource: started);
            context.Device.Capabilities = context.Device.Capabilities with
            {
                PerformancePresets = new HashSet<PerformancePreset>
                    { PerformancePreset.Silent, PerformancePreset.Balanced, PerformancePreset.Performance, PerformancePreset.BatterySaver },
                FanModes = new HashSet<FanMode> { FanMode.Automatic, FanMode.Fixed },
                LightingEffects = new HashSet<LightingEffect> { LightingEffect.Off, LightingEffect.Static },
                SupportsOrdinaryThermalControlOnUnclassifiedExternalPower = true,
                SupportsDirectManualFanTransitions = true,
                ReportsPerformanceWithManualFans = true,
            };
            context.Device.FanTargetsAvailable = true;
            context.Device.AdapterPowerState = started == PowerSource.PluggedIn
                ? AdapterPowerState.FullPower280W : AdapterPowerState.Unknown;
            context.Telemetry.Current = CreateTelemetry(PowerSource.ExternalUnknown);
            await context.Runtime.ObserveAsync(CancellationToken.None);
            ProfileSet profiles = context.Runtime.GetStatus().Profiles;
            Assert.Equal(ControlOperationStatus.Stored, (await context.Runtime.UpdateProfilesAsync(
                profiles with { UsbC = profiles.UsbC with { Performance = PerformancePreset.Silent } },
                CancellationToken.None)).Status);
            var observed = new JsonArray();
            foreach ((string step, AdapterPowerState adapter) in steps)
            {
                context.Device.AdapterPowerState = adapter;
                int setters = context.Device.TotalSetterCalls;
                switch (step)
                {
                    case "choose":
                        ControlOperationResult[] results =
                        [
                            await context.Runtime.SetPerformanceOverrideAsync(
                                new ManualOverride<PerformancePreset>(PerformancePreset.Performance, temporary), CancellationToken.None),
                            await context.Runtime.SetLightingOverrideAsync(
                                new(LightingSettingsFactory.Static(new RgbColor(12, 34, 56), 60), temporary), CancellationToken.None),
                            await context.Runtime.SetFanControlOverrideAsync(new(FanMode.Fixed, temporary),
                                new FanControlSettings(FanMode.Fixed, 3700, ManualFanCurve.Default), CancellationToken.None),
                        ];
                        Assert.All(results, result => Assert.Equal(ControlOperationStatus.Applied, result.Status));
                        break;
                    case "classify":
                        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
                        break;
                    default:
                        context.Telemetry.Current = CreateTelemetry(
                            step == "battery" ? PowerSource.Battery : PowerSource.ExternalUnknown);
                        await context.Runtime.HandlePowerSourceChangedAsync(CancellationToken.None);
                        break;
                }
                ServiceStatusSnapshot status = context.Runtime.GetStatus();
                observed.Add(new JsonObject
                {
                    ["step"] = step,
                    ["adapter"] = (int)adapter,
                    ["activePowerSource"] = (int)status.ActivePowerSource,
                    ["performance"] = (int?)status.PerformanceOverride?.Value,
                    ["fan"] = (int?)status.FanOverride?.Value,
                    ["lighting"] = (int?)status.LightingOverride?.Value.Effect,
                    ["desiredPerformance"] = (int)status.DesiredState.Performance.Value,
                    ["setters"] = context.Device.TotalSetterCalls - setters,
                });
            }
            return new JsonObject { ["sequence"] = name, ["started"] = (int)started, ["steps"] = observed };
        }

        const AdapterPowerState full = AdapterPowerState.FullPower280W;
        const AdapterPowerState unknown = AdapterPowerState.Unknown;
        const AdapterPowerState usbC = AdapterPowerState.UsbCPower100W;
        const PowerSource held = PowerSource.PluggedIn;
        const PowerSource never = PowerSource.ExternalUnknown;
        return
        [
            await Sequence("the held class is confirmed again", held,
                ("classify", unknown), ("choose", unknown), ("classify", unknown), ("classify", full)),
            await Sequence("the other external class is classified", held,
                ("classify", unknown), ("choose", unknown), ("classify", usbC), ("classify", full)),
            await Sequence("nothing is classified until the adapter is unplugged", held,
                ("classify", unknown), ("choose", unknown), ("classify", unknown), ("battery", full), ("external", full)),
            await Sequence("nothing is classified in the next power generation either", held,
                ("classify", unknown), ("choose", unknown), ("battery", unknown), ("external", unknown), ("classify", full)),
            await Sequence("no class was held", never,
                ("classify", unknown), ("choose", unknown), ("classify", unknown), ("classify", usbC), ("classify", full)),
        ];
    }

    private async Task<JsonArray> ObserveNativeUnconfirmedWritesAsync()
    {
        var battery = new NativeHandbackBattery(80, true, false);
        (string? Family, NativeHandbackItem? Item)[] rows =
        [
            ("performance", HandbackItem("performance", 2, performance: "Balanced")),
            ("hyperBoost", HandbackItem("hyperBoost", 2)),
            ("fan", HandbackItem("fan", 12, fanMode: "Automatic")),
            ("battery", HandbackItem("battery", 60, battery: battery)),
            ("temporaryCharge", HandbackItem("temporaryCharge", 70, battery: battery with { Temporary = true })),
            (null, null),
        ];
        var observed = new JsonArray();
        foreach ((string? family, NativeHandbackItem? item) in rows)
        {
            NativeHandbackStore store = item is null
                ? StoreFor(null, Bound(PendingHandback(rows[0].Item!)))
                : HandbackStore(PendingHandback(item), out _);
            TestContext context = CreateContext(providerAvailable: true, initialize: false, nativeHandbackStore: store);
            context.Runtime.Initialize(await context.Store.LoadAsync(CancellationToken.None), PowerSource.PluggedIn,
                PersistentOverrideState.Empty, recoveringUnexpectedExit: true, recoveringManagedRun: false);
            context.Provider.Available = false;
            await context.Runtime.ObserveAsync(CancellationToken.None);
            observed.Add(new JsonObject
            {
                ["family"] = family,
                ["unconfirmedWrites"] = new JsonArray(
                    [.. context.Runtime.GetStatus().UnconfirmedWrites.Select(subsystem => JsonValue.Create((int)subsystem))]),
            });
        }
        return observed;
    }

    private sealed class ExactHostRegistry(string? bios) : IRegistryValueSource
    {
        public object? Read(RegistryHive hive, RegistryView view, string key, string valueName) => valueName switch
        {
            "SystemManufacturer" => "Razer",
            "SystemProductName" => "Blade 16 - RZ09-0581",
            "SystemSKU" => "RZ09-05819EN4",
            "BIOSVersion" => bios,
            _ => null,
        };
    }

    private sealed class ExactHostPlatform : IWindowsPlatformEvidenceSource
    {
        public WindowsPlatformEvidence Read() => new(true, true, new Version(10, 0, 26200), Architecture.X64);
    }
}
