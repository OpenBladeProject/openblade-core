using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// The native Service admits HyperBoost entry and reconciles with a saved GPU clock
// tuning as managed does. These rows pin what managed replies and writes on each
// path with a saved tuning: the entry (IsSupportedHyperBoostRestoreIntent admits
// the intent when the GPU overclock capability is ReadWrite) and every
// ApplyFullTransitionAsync trigger the native Service has. The Rust tests replay
// each step on the native rig and name every deviation.
public sealed partial class ServiceControlRuntimeTests
{
    private const string NativeGpuTuningRestoreVectors = "gpu-tuning-restore-vectors.json";
    private const string RegenerateNativeGpuTuningRestoreVectors =
        "OPENBLADE_REGENERATE_NATIVE_GPU_TUNING_RESTORE_VECTORS";

    private const string NativeGpuTuningRestoreComment =
        "Recorded by ServiceControlRuntimeTests.NativeGpuTuningRestoreVectors; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_GPU_TUNING_RESTORE_VECTORS set to this directory. An entry row creates "
        + "the pad-less HyperBoost context on PluggedIn with RZ09-0581's GPU overclock envelope (core "
        + "-1000..400, memory -1000..3000, ReadWrite), stores a persistent Balanced performance override "
        + "with enabled GPU clock tuning (core 125, memory 500), which applies Balanced and the offsets, "
        + "and then runs its steps. match: enter HyperBoost with the confirmed offsets equal to the tuning. "
        + "drifted: the confirmed offsets read core 0, memory 0 before the entry. reenter: enter, "
        + "SetGpuClockTuningAsync with core 150, memory 600 while HyperBoost is owned, exit, enter again. "
        + "batteryBoundary: enter, then HandlePowerSourceChangedAsync to Battery, which exits the owned HyperBoost. "
        + "A reconcile row starts a runtime on PluggedIn whose saved profiles are Balanced plugged in with "
        + "enabled tuning core 125, memory 500, Battery Saver on battery without tuning and a Game rule that "
        + "overrides only the plugged-in preset (Performance); it reports Game, which applies Performance "
        + "and the tuning, and runs its steps in order. leaseExpired is ExpireApplicationContextAsync after "
        + "the 15 s lease; gameReported reports Game; powerUnchanged, powerToBattery and powerToPluggedIn are "
        + "HandlePowerSourceChangedAsync; resumeUnchangedAfterDeferral enters the LowPowerGate, reports "
        + "Other.exe, which it defers, leaves the gate and handles the unchanged source; offsetsDrifted sets "
        + "the confirmed offsets to core 0, memory 0 outside OpenBlade; presetDrifted sets Silent outside "
        + "OpenBlade; reapply is ReapplyChangedSettingsAsync. A startup row runs ActivateUserAsync for the saved "
        + "profiles on a second runtime with firmware at Silent and offsets core 0, memory 0, then the same "
        + "user again, an observation and ReapplyChangedSettingsAsync after the offsets drift to core 0, "
        + "memory 0 again. profileSaved runs ReconcileStartupProfileAsync, then UpdateProfilesAsync with the "
        + "plugged-in tuning changed to core 150, memory 600. The Same rule overrides the plugged-in preset with the "
        + "power profile's own (Balanced). sameThenOther and sameThenLease report Same, then another application or "
        + "the lease expiry; the Drift rows set the confirmed offsets to core 0, memory 0 outside OpenBlade between "
        + "them; gameDriftThenOther and startupDriftThenGame do so beside a preset change; "
        + "driftedOverBatteryRoundTripGame does so before a round trip to battery; sameProfileSaved changes the "
        + "active Same rule's plugged-in preset to Silent. sameDriftOtherSame and gameDriftOtherGame report an "
        + "application, drift the offsets, then report another application, the first application again and the "
        + "other again; sameDriftLeaseGame lets the lease expire after the drift; sameDriftOtherPowerUnchangedSame "
        + "handles an unchanged source between the reports; sameDriftObserveOther observes the drift first; "
        + "sameDriftOverLowPowerOther drifts the offsets inside the low-power gate, leaves it and handles the "
        + "unchanged source; sameNullOffsetsOther clears the confirmed offsets, which the device then does not "
        + "report. Each step "
        + "records the reply when the call has one, the changes outside OpenBlade the status publishes, the performance, HyperBoost, fan and GPU writes it "
        + "made, the GPU management calls, the confirmed state after it, the desired tuning and whether "
        + "the status then blocks writes.";

    private static readonly GpuClockTuningSettings NativeGpuTuningRestoreSaved =
        new(true, new GpuClockOffsetSettings(125, 500));

    [Fact]
    public async Task NativeGpuTuningRestoreVectors_MatchManagedRuntime()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeGpuTuningRestoreVectors);
        var entries = new JsonArray();
        foreach (string name in new[] { "match", "drifted", "reenter", "batteryBoundary" })
        {
            entries.Add(await NativeGpuTuningEntryAsync(name));
        }

        var reconciles = new JsonArray();
        foreach (JsonObject row in await NativeGpuTuningReconcilesAsync())
        {
            reconciles.Add(row);
        }

        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, NativeGpuTuningRestoreVectors)
            : Path.Combine(output, NativeGpuTuningRestoreVectors);
        if (!string.IsNullOrEmpty(output))
        {
            // One row per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":")
                .Append(JsonValue.Create(NativeGpuTuningRestoreComment).ToJsonString())
                .Append(",\n\"entries\":[\n")
                .AppendJoin(",\n", entries.Select(row => row!.ToJsonString()))
                .Append("\n],\n\"reconciles\":[\n")
                .AppendJoin(",\n", reconciles.Select(row => row!.ToJsonString()))
                .Append("\n]\n}\n");
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        JsonObject recorded = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
        Assert.Equal(["comment", "entries", "reconciles"], recorded.Select(member => member.Key).ToArray());
        Assert.Equal(NativeGpuTuningRestoreComment, recorded["comment"]!.GetValue<string>());
        Assert.True(JsonNode.DeepEquals(recorded["entries"], entries), entries.ToJsonString());
        Assert.True(JsonNode.DeepEquals(recorded["reconciles"], reconciles), reconciles.ToJsonString());
    }

    private async Task<JsonObject> NativeGpuTuningEntryAsync(string name)
    {
        // Each row starts from empty stores so no row inherits another's state.
        if (Directory.Exists(directory))
        {
            Directory.Delete(directory, recursive: true);
        }

        Directory.CreateDirectory(directory);
        TestContext context = CreateContext(
            true,
            initialPowerSource: PowerSource.PluggedIn,
            hyperBoostPadDiscoverySource: new FixedCoolingPadDiscoverySource(CoolingPadConnectionState.Absent),
            hyperBoostOwnershipJournalStore: new RecordingHyperBoostOwnershipJournalStore());
        using ServiceControlRuntime runtime = context.Runtime;
        ConfigurePadlessHyperBoost(context);
        context.Device.Capabilities = context.Device.Capabilities with
        {
            GpuOverclock = new GpuOverclockCapabilities(
                new DeviceNumericRange(-1000, 400, null),
                new DeviceNumericRange(-1000, 3000, null),
                DeviceFeatureAccess.ReadWrite),
        };
        await runtime.ObserveAsync(CancellationToken.None);
        ControlOperationResult saved = await runtime.SetPerformanceConfigurationOverrideAsync(
            new PerformanceOverride(PerformancePreset.Balanced, OverrideLifetime.Persistent)
            {
                GpuClockTuning = NativeGpuTuningRestoreSaved,
            },
            CancellationToken.None);
        Assert.True(saved.Status == ControlOperationStatus.Applied, saved.Message);
        Assert.Equal(
            new GpuClockOffsetSettings(125, 500),
            context.Device.ConfirmedState.GpuClockOffsets?.Current);

        var steps = new JsonArray();
        async Task Step(string step, Func<Task<ControlOperationResult>> run)
        {
            NativeGpuTuningCounters before = NativeGpuTuningCounters.Of(context);
            ControlOperationResult result = await run();
            steps.Add(NativeGpuTuningStep(context, step, result, before));
        }

        if (name == "drifted")
        {
            NativeGpuTuningOffsets(context, GpuClockOffsetSettings.Default);
        }

        await Step("enter", () => runtime.SetHyperBoostAsync(true, CancellationToken.None));
        if (name == "reenter")
        {
            await Step("tune", () => runtime.SetGpuClockTuningAsync(
                new GpuClockTuningSettings(true, new GpuClockOffsetSettings(150, 600)),
                OverrideLifetime.Persistent,
                static () => true,
                CancellationToken.None));
            await Step("exit", () => runtime.SetHyperBoostAsync(false, CancellationToken.None));
            await Step("enterAgain", () => runtime.SetHyperBoostAsync(true, CancellationToken.None));
        }

        if (name == "batteryBoundary")
        {
            NativeGpuTuningCounters before = NativeGpuTuningCounters.Of(context);
            context.Telemetry.Current = CreateTelemetry(PowerSource.Battery);
            await runtime.HandlePowerSourceChangedAsync(CancellationToken.None);
            steps.Add(NativeGpuTuningStep(context, "powerToBattery", null, before));
        }

        return new JsonObject { ["name"] = name, ["steps"] = steps };
    }

    private async Task<List<JsonObject>> NativeGpuTuningReconcilesAsync()
    {
        DeviceCapabilities capabilities = NativeProfileDeviceCapabilities(out ProfileSetValidator validator);
        Assert.Equal(DeviceFeatureAccess.ReadWrite, capabilities.GpuOverclock?.Access);
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet profiles = defaults with
        {
            PluggedIn = defaults.PluggedIn with { GpuClockTuning = NativeGpuTuningRestoreSaved },
            Battery = defaults.Battery with { Performance = PerformancePreset.BatterySaver },
            ApplicationProfiles =
            [
                new ApplicationProfileDefinition(
                    Guid.Parse("aaaaaaaa-0000-4000-8000-000000000011"),
                    "Game",
                    @"C:\Games\Game.exe",
                    ApplicationActivationMode.Foreground,
                    new ApplicationProfileOverrideSet
                    {
                        PluggedIn = new ApplicationPowerProfileOverride { Performance = PerformancePreset.Performance },
                    }),
                // A rule whose preset is the power profile's own, so reporting it
                // changes no preset and leaves only the tuning to compare.
                new ApplicationProfileDefinition(
                    Guid.Parse("aaaaaaaa-0000-4000-8000-000000000099"),
                    "Same",
                    @"C:\Games\Same.exe",
                    ApplicationActivationMode.Foreground,
                    new ApplicationProfileOverrideSet
                    {
                        PluggedIn = new ApplicationPowerProfileOverride { Performance = PerformancePreset.Balanced },
                    }),
            ],
        };
        Guid instance = Guid.Parse("cccccccc-bbbb-cccc-dddd-000000000012");
        long sequence = 0;
        string profilePath = Path.Combine(directory, "profiles.json");
        string preferencesPath = Path.Combine(directory, "battery-preferences.json");
        string markerPath = Path.Combine(directory, "battery-configuration.commit.json");

        // A runtime as the lifecycle recorder starts one: initialized on AC with
        // the saved profiles, then reporting Game, which applies Performance
        // and the plugged-in tuning.
        async Task<(TestContext Context, HeldLeaseTimeProvider Clock)> StartedAsync()
        {
            // Each runtime starts from the saved profiles, whatever an earlier row saved.
            Directory.CreateDirectory(directory);
            SeedConfiguration(
                profilePath,
                preferencesPath,
                markerPath,
                new BatteryConfiguration(profiles, new BatteryAutomationPreferences(), Recovered: false));
            var clock = new HeldLeaseTimeProvider();
            TestContext started = CreateContext(
                providerAvailable: true,
                initialize: false,
                profileValidator: validator,
                timeProvider: clock);
            started.Device.Capabilities = capabilities;
            BatteryConfiguration loaded = await started.Store.LoadAsync(CancellationToken.None);
            Assert.True(loaded.IsAuthoritative);
            started.Runtime.Initialize(loaded, PowerSource.PluggedIn, PersistentOverrideState.Empty);
            await started.Runtime.ObserveAsync(CancellationToken.None);
            return (started, clock);
        }

        Task<ControlOperationResult> Report(TestContext on, string? path) =>
            on.Runtime.ReportApplicationContextAsync(
                new ReportApplicationContextRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid(), instance, ++sequence, path),
                () => true,
                CancellationToken.None);

        async Task PowerChanged(TestContext on, PowerSource power)
        {
            on.Telemetry.Current = CreateTelemetry(power);
            await on.Runtime.HandlePowerSourceChangedAsync(CancellationToken.None);
        }

        async Task Step(TestContext on, JsonArray steps, string step, Func<Task<ControlOperationResult?>> run)
        {
            NativeGpuTuningCounters before = NativeGpuTuningCounters.Of(on);
            ControlOperationResult? result = await run();
            steps.Add(NativeGpuTuningStep(on, step, result, before));
        }

        async Task<ControlOperationResult?> Void(Func<Task> run)
        {
            await run();
            return null;
        }

        async Task WaitForPowerProfile(TestContext on)
        {
            using var bounded = new CancellationTokenSource(TimeSpan.FromSeconds(10));
            while (on.Runtime.GetStatus().DesiredState?.Performance.Source != SettingValueSource.PowerProfile)
            {
                await Task.Delay(TimeSpan.FromMilliseconds(5), bounded.Token);
            }
        }

        var rows = new List<JsonObject>();
        async Task Row(string name, Func<TestContext, HeldLeaseTimeProvider, JsonArray, Task> run)
        {
            (TestContext context, HeldLeaseTimeProvider clock) = await StartedAsync();
            using ServiceControlRuntime runtime = context.Runtime;
            var steps = new JsonArray();
            await run(context, clock, steps);
            rows.Add(new JsonObject { ["name"] = name, ["steps"] = steps });
        }

        await Row("lifecycle", async (context, clock, steps) =>
        {
            await Step(context, steps, "gameReported", () => Report(context, @"C:\Games\Game.exe")!);
            await Step(context, steps, "leaseExpired", () => Void(async () =>
            {
                clock.ExpireLeases();
                await WaitForPowerProfile(context);
                await context.Runtime.ObserveAsync(CancellationToken.None);
            }));
            await Step(context, steps, "gameReportedAgain", () => Report(context, @"C:\Games\Game.exe")!);
            await Step(context, steps, "powerUnchanged", () => Void(() => PowerChanged(context, PowerSource.PluggedIn)));
            await Step(context, steps, "powerToBattery", () => Void(() => PowerChanged(context, PowerSource.Battery)));
            await Step(context, steps, "powerToPluggedIn", () => Void(() => PowerChanged(context, PowerSource.PluggedIn)));
            await Step(context, steps, "resumeUnchangedAfterDeferral", () => Void(async () =>
            {
                context.LowPowerGate.Enter();
                ControlOperationResult deferred = await Report(context, @"C:\Tools\Other.exe");
                Assert.Equal(ControlOperationStatus.Blocked, deferred.Status);
                context.LowPowerGate.Exit();
                await PowerChanged(context, PowerSource.PluggedIn);
            }));
        });

        await Row("offsetsDrifted", async (context, _, steps) =>
        {
            await Step(context, steps, "gameReported", () => Report(context, @"C:\Games\Game.exe")!);
            NativeGpuTuningOffsets(context, GpuClockOffsetSettings.Default);
            await Step(context, steps, "powerUnchanged", () => Void(() => PowerChanged(context, PowerSource.PluggedIn)));
            await Step(context, steps, "reapply", () => context.Runtime.ReapplyChangedSettingsAsync(
                () => true, CancellationToken.None)!);
        });

        await Row("driftedOverBatteryRoundTrip", async (context, _, steps) =>
        {
            await Step(context, steps, "gameReported", () => Report(context, @"C:\Games\Game.exe")!);
            await Step(context, steps, "powerToBattery", () => Void(() => PowerChanged(context, PowerSource.Battery)));
            context.Device.ConfirmedState = context.Device.ConfirmedState with
            {
                Performance = PerformancePreset.Silent,
            };
            NativeGpuTuningOffsets(context, GpuClockOffsetSettings.Default);
            await Step(context, steps, "powerToPluggedIn", () => Void(() => PowerChanged(context, PowerSource.PluggedIn)));
        });

        await Row("presetDrifted", async (context, _, steps) =>
        {
            await Step(context, steps, "gameReported", () => Report(context, @"C:\Games\Game.exe")!);
            context.Device.ConfirmedState = context.Device.ConfirmedState with { Performance = PerformancePreset.Silent };
            await Step(context, steps, "powerUnchanged", () => Void(() => PowerChanged(context, PowerSource.PluggedIn)));
        });

        // Offsets another tool changed while an application's rule is active:
        // the next report or the lease expiry compares them as managed does.
        await Row("sameThenOther", async (context, _, steps) =>
        {
            await Step(context, steps, "sameReported", () => Report(context, @"C:\Games\Same.exe")!);
            await Step(context, steps, "otherReported", () => Report(context, @"C:\Tools\Other.exe")!);
        });
        await Row("sameDriftThenOther", async (context, _, steps) =>
        {
            await Step(context, steps, "sameReported", () => Report(context, @"C:\Games\Same.exe")!);
            NativeGpuTuningOffsets(context, GpuClockOffsetSettings.Default);
            await Step(context, steps, "otherReported", () => Report(context, @"C:\Tools\Other.exe")!);
        });
        await Row("sameThenLease", async (context, clock, steps) =>
        {
            await Step(context, steps, "sameReported", () => Report(context, @"C:\Games\Same.exe")!);
            await Step(context, steps, "leaseExpired", () => Void(async () =>
            {
                clock.ExpireLeases();
                await WaitForPowerProfile(context);
                await context.Runtime.ObserveAsync(CancellationToken.None);
            }));
        });
        await Row("sameDriftThenLease", async (context, clock, steps) =>
        {
            await Step(context, steps, "sameReported", () => Report(context, @"C:\Games\Same.exe")!);
            NativeGpuTuningOffsets(context, GpuClockOffsetSettings.Default);
            await Step(context, steps, "leaseExpired", () => Void(async () =>
            {
                clock.ExpireLeases();
                await WaitForPowerProfile(context);
                await context.Runtime.ObserveAsync(CancellationToken.None);
            }));
        });
        await Row("gameDriftThenOther", async (context, _, steps) =>
        {
            await Step(context, steps, "gameReported", () => Report(context, @"C:\Games\Game.exe")!);
            NativeGpuTuningOffsets(context, GpuClockOffsetSettings.Default);
            await Step(context, steps, "otherReported", () => Report(context, @"C:\Tools\Other.exe")!);
        });
        await Row("startupDriftThenGame", async (context, _, steps) =>
        {
            await Step(context, steps, "startup", () => Void(
                () => context.Runtime.ReconcileStartupProfileAsync(CancellationToken.None)));
            NativeGpuTuningOffsets(context, GpuClockOffsetSettings.Default);
            await Step(context, steps, "gameReported", () => Report(context, @"C:\Games\Game.exe")!);
        });
        await Row("driftedOverBatteryRoundTripGame", async (context, _, steps) =>
        {
            await Step(context, steps, "gameReported", () => Report(context, @"C:\Games\Game.exe")!);
            NativeGpuTuningOffsets(context, GpuClockOffsetSettings.Default);
            await Step(context, steps, "powerToBattery", () => Void(() => PowerChanged(context, PowerSource.Battery)));
            await Step(context, steps, "powerToPluggedIn", () => Void(() => PowerChanged(context, PowerSource.PluggedIn)));
        });
        // How long managed's pause lasts over offsets another tool changed: it
        // compares the prior and the new desired tuning, which no read, lease
        // expiry or resume replaces, so every reconciliation after the change
        // pauses until the offsets match again.
        await Row("sameDriftOtherSame", async (context, _, steps) =>
        {
            await Step(context, steps, "sameReported", () => Report(context, @"C:\Games\Same.exe")!);
            NativeGpuTuningOffsets(context, GpuClockOffsetSettings.Default);
            await Step(context, steps, "otherReported", () => Report(context, @"C:\Tools\Other.exe")!);
            await Step(context, steps, "sameReportedAgain", () => Report(context, @"C:\Games\Same.exe")!);
            await Step(context, steps, "otherReportedAgain", () => Report(context, @"C:\Tools\Other.exe")!);
        });
        await Row("gameDriftOtherGame", async (context, _, steps) =>
        {
            await Step(context, steps, "gameReported", () => Report(context, @"C:\Games\Game.exe")!);
            NativeGpuTuningOffsets(context, GpuClockOffsetSettings.Default);
            await Step(context, steps, "otherReported", () => Report(context, @"C:\Tools\Other.exe")!);
            await Step(context, steps, "gameReportedAgain", () => Report(context, @"C:\Games\Game.exe")!);
            await Step(context, steps, "otherReportedAgain", () => Report(context, @"C:\Tools\Other.exe")!);
        });
        await Row("sameDriftLeaseGame", async (context, clock, steps) =>
        {
            await Step(context, steps, "sameReported", () => Report(context, @"C:\Games\Same.exe")!);
            NativeGpuTuningOffsets(context, GpuClockOffsetSettings.Default);
            await Step(context, steps, "leaseExpired", () => Void(async () =>
            {
                clock.ExpireLeases();
                await WaitForPowerProfile(context);
                await context.Runtime.ObserveAsync(CancellationToken.None);
            }));
            await Step(context, steps, "gameReported", () => Report(context, @"C:\Games\Game.exe")!);
        });
        await Row("sameDriftOtherPowerUnchangedSame", async (context, _, steps) =>
        {
            await Step(context, steps, "sameReported", () => Report(context, @"C:\Games\Same.exe")!);
            NativeGpuTuningOffsets(context, GpuClockOffsetSettings.Default);
            await Step(context, steps, "otherReported", () => Report(context, @"C:\Tools\Other.exe")!);
            await Step(context, steps, "powerUnchanged", () => Void(() => PowerChanged(context, PowerSource.PluggedIn)));
            await Step(context, steps, "sameReportedAgain", () => Report(context, @"C:\Games\Same.exe")!);
        });
        await Row("sameDriftObserveOther", async (context, _, steps) =>
        {
            await Step(context, steps, "sameReported", () => Report(context, @"C:\Games\Same.exe")!);
            NativeGpuTuningOffsets(context, GpuClockOffsetSettings.Default);
            await Step(context, steps, "observeDrifted", () => Void(
                () => context.Runtime.ObserveAsync(CancellationToken.None)));
            await Step(context, steps, "otherReported", () => Report(context, @"C:\Tools\Other.exe")!);
            await Step(context, steps, "sameReportedAgain", () => Report(context, @"C:\Games\Same.exe")!);
        });
        // The offsets change while the machine is in low power, and the first
        // reconciliation after the resume still compares them.
        await Row("sameDriftOverLowPowerOther", async (context, _, steps) =>
        {
            await Step(context, steps, "sameReported", () => Report(context, @"C:\Games\Same.exe")!);
            await Step(context, steps, "resumeUnchangedDrifted", () => Void(async () =>
            {
                context.LowPowerGate.Enter();
                NativeGpuTuningOffsets(context, GpuClockOffsetSettings.Default);
                context.LowPowerGate.Exit();
                await PowerChanged(context, PowerSource.PluggedIn);
            }));
            await Step(context, steps, "otherReported", () => Report(context, @"C:\Tools\Other.exe")!);
        });
        // Offsets the device does not report are not a change: the tuning applies.
        await Row("sameNullOffsetsOther", async (context, _, steps) =>
        {
            await Step(context, steps, "sameReported", () => Report(context, @"C:\Games\Same.exe")!);
            context.Device.ConfirmedState = context.Device.ConfirmedState with { GpuClockOffsets = null };
            await Step(context, steps, "otherReported", () => Report(context, @"C:\Tools\Other.exe")!);
            await Step(context, steps, "sameReportedAgain", () => Report(context, @"C:\Games\Same.exe")!);
        });
        // A save that changes the active rule's preset, with its tuning agreed.
        await Row("sameProfileSaved", async (context, _, steps) =>
        {
            await Step(context, steps, "sameReported", () => Report(context, @"C:\Games\Same.exe")!);
            ProfileSet current = context.Runtime.GetStatus().Profiles!;
            ApplicationProfileDefinition same = current.ApplicationProfiles[1];
            ProfileSet edited = current with
            {
                ApplicationProfiles =
                [
                    current.ApplicationProfiles[0],
                    same with
                    {
                        Overrides = same.Overrides with
                        {
                            PluggedIn = same.Overrides.PluggedIn! with { Performance = PerformancePreset.Silent },
                        },
                    },
                    .. current.ApplicationProfiles.Skip(2),
                ],
            };
            await Step(context, steps, "profileSaved", () => context.Runtime.UpdateProfilesAsync(
                edited, CancellationToken.None)!);
        });

        await Row("profileSaved", async (context, _, steps) =>
        {
            await Step(context, steps, "startup", () => Void(
                () => context.Runtime.ReconcileStartupProfileAsync(CancellationToken.None)));
            ProfileSet current = context.Runtime.GetStatus().Profiles!;
            ProfileSet retuned = current with
            {
                PluggedIn = current.PluggedIn with
                {
                    GpuClockTuning = new GpuClockTuningSettings(true, new GpuClockOffsetSettings(150, 600)),
                },
            };
            await Step(context, steps, "profileSaved", () => context.Runtime.UpdateProfilesAsync(
                retuned, CancellationToken.None)!);
        });

        // The native tick activates the console user it first sees; managed
        // activates the user of the first admitted request.
        var user = new System.Security.Principal.SecurityIdentifier("S-1-5-21-111-222-333-1001");
        BatteryConfiguration saved = await (await StartedAsync()).Context.Store.LoadAsync(CancellationToken.None);
        var users = new MappedUserConfigurationRepository(
            new Dictionary<string, BatteryConfiguration> { [user.Value] = saved },
            Path.Combine(directory, "users"));
        TestContext activating = CreateContext(
            providerAvailable: true,
            initialPowerSource: PowerSource.PluggedIn,
            initialize: false,
            profileValidator: validator,
            userConfigurationRepository: users);
        using ServiceControlRuntime activation = activating.Runtime;
        activating.Device.Capabilities = capabilities;
        activating.Telemetry.Current = CreateTelemetry(PowerSource.PluggedIn);
        activation.Initialize(saved, PowerSource.PluggedIn, PersistentOverrideState.Empty);
        await activation.ObserveAsync(CancellationToken.None);
        activating.Device.ConfirmedState = activating.Device.ConfirmedState with
        {
            Performance = PerformancePreset.Silent,
        };
        NativeGpuTuningOffsets(activating, GpuClockOffsetSettings.Default);
        var startup = new JsonArray();
        await Step(activating, startup, "userActivated", () => Void(
            () => activation.ActivateUserAsync(user, () => true, CancellationToken.None)));
        await Step(activating, startup, "sameUserReactivated", () => Void(
            () => activation.ActivateUserAsync(user, () => true, CancellationToken.None)));
        NativeGpuTuningOffsets(activating, GpuClockOffsetSettings.Default);
        await Step(activating, startup, "observeDrifted", () => Void(
            () => activation.ObserveAsync(CancellationToken.None)));
        await Step(activating, startup, "reapply", () => activation.ReapplyChangedSettingsAsync(
            () => true, CancellationToken.None)!);
        rows.Add(new JsonObject { ["name"] = "startup", ["steps"] = startup });
        return rows;
    }

    private static void NativeGpuTuningOffsets(TestContext context, GpuClockOffsetSettings offsets) =>
        context.Device.ConfirmedState = context.Device.ConfirmedState with
        {
            GpuClockOffsets = new GpuClockOffsetCapabilities(
                "Test NVIDIA GPU",
                new GpuClockOffsetRange(-1000, 400, offsets.CoreMegahertz),
                new GpuClockOffsetRange(-1000, 3000, offsets.MemoryMegahertz)),
        };

    private readonly record struct NativeGpuTuningCounters(
        int Performance,
        int HyperBoost,
        int Fans,
        int Gpu,
        int GpuCalls)
    {
        public static NativeGpuTuningCounters Of(TestContext context) => new(
            context.Device.PerformanceSetCalls,
            context.Device.HyperBoostSetCalls,
            context.Device.FanSetCalls,
            context.Device.GpuClockSetCalls,
            context.Device.GpuManagementCalls.Count);
    }

    private static JsonObject NativeGpuTuningStep(
        TestContext context,
        string step,
        ControlOperationResult? result,
        NativeGpuTuningCounters before)
    {
        ServiceStatusSnapshot status = context.Runtime.GetStatus();
        ConfirmedDeviceState confirmed = context.Device.ConfirmedState;
        GpuClockOffsetSettings? offsets = confirmed.GpuClockOffsets?.Current;
        GpuClockTuningSettings? desired = status.DesiredState?.GpuClockTuning;
        return new JsonObject
        {
            ["step"] = step,
            ["status"] = result is null ? null : (int)result.Status,
            ["message"] = result?.Message,
            ["performanceWrites"] = context.Device.PerformanceSetCalls - before.Performance,
            ["hyperBoostWrites"] = context.Device.HyperBoostSetCalls - before.HyperBoost,
            ["fanWrites"] = context.Device.FanSetCalls - before.Fans,
            ["gpuWrites"] = context.Device.GpuClockSetCalls - before.Gpu,
            ["gpuCalls"] = new JsonArray(context.Device.GpuManagementCalls
                .Skip(before.GpuCalls)
                .Select(call => (JsonNode)call)
                .ToArray()),
            ["performance"] = confirmed.Performance?.ToString(),
            ["hyperBoostActive"] = confirmed.HyperBoostActive,
            ["offsets"] = offsets is null
                ? null
                : new JsonObject
                {
                    ["coreMegahertz"] = offsets.CoreMegahertz,
                    ["memoryMegahertz"] = offsets.MemoryMegahertz,
                },
            ["gpuManagement"] = context.Device.GpuClockOffsetManagementState.ToString(),
            ["desiredTuning"] = desired is null
                ? null
                : new JsonObject
                {
                    ["enabled"] = desired.Enabled,
                    ["coreMegahertz"] = desired.EffectiveOffsets.CoreMegahertz,
                    ["memoryMegahertz"] = desired.EffectiveOffsets.MemoryMegahertz,
                },
            ["writesBlocked"] = status.WritesBlocked,
            ["externalChanges"] = new JsonArray(status.ExternalChanges
                .Select(change => (JsonNode)change.ToString())
                .ToArray()),
        };
    }
}
