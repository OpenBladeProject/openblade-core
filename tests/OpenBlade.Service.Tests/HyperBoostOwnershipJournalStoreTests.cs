using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Service;

namespace OpenBlade.Service.Tests;

public sealed class HyperBoostOwnershipJournalStoreTests : IDisposable
{
    private readonly string directory = Path.Combine(
        Path.GetTempPath(),
        "OpenBlade.HyperBoostOwnershipJournalStoreTests",
        Guid.NewGuid().ToString("N"));

    [Theory]
    [InlineData((int)HyperBoostOwnershipJournalState.EnablePending)]
    [InlineData((int)HyperBoostOwnershipJournalState.OwnedConfirmed)]
    [InlineData((int)HyperBoostOwnershipJournalState.RestorePending)]
    [InlineData((int)HyperBoostOwnershipJournalState.Relinquished)]
    public async Task WriteAndLoad_RoundTripsExactOwnershipState(
        int stateValue)
    {
        var state = (HyperBoostOwnershipJournalState)stateValue;
        Guid transitionId = Guid.Parse("c105c95c-0c7b-49be-95c0-9a08252976e9");
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        var store = new HyperBoostOwnershipJournalStore(path);
        var expected = new HyperBoostOwnershipJournal(
            state,
            PerformancePreset.Performance,
            new DateTimeOffset(2026, 8, 11, 12, 0, 0, TimeSpan.Zero))
        {
            RestorePowerSource = PowerSource.UsbC,
            RestoreUsesCurrentPowerDestination = true,
            RestoreIntent = new HyperBoostRestoreIntent(
                PerformancePreset.Custom,
                CustomPerformanceSettings.Default,
                GpuClockTuningSettings.Disabled,
                new FanControlSettings(
                    FanMode.Fixed,
                    3200,
                    ManualFanCurve.Default)),
            RecoveryBaseline = state ==
                    HyperBoostOwnershipJournalState.RestorePending
                ? new HyperBoostRecoveryBaseline(
                    Performance: null,
                    FanMode.Maximum,
                    HyperBoostActive: false,
                    CustomPerformanceSettings.Default,
                    new GpuClockOffsetSettings(75, 150))
                : null,
            RestoreRetryDisposition = state ==
                    HyperBoostOwnershipJournalState.RestorePending
                ? HyperBoostRestoreRetryDisposition.DeferredPreSubmission
                : HyperBoostRestoreRetryDisposition.None,
            RestoreRetryTarget = state ==
                    HyperBoostOwnershipJournalState.RestorePending
                ? HyperBoostRestoreRetryTarget.ExactJournalIntent
                : HyperBoostRestoreRetryTarget.None,
            TransitionId = transitionId,
        };

        string? writtenSha256 =
            await store.WriteAsync(expected, CancellationToken.None);
        HyperBoostOwnershipJournalLoadResult loaded =
            await store.LoadAsync(CancellationToken.None);

        Assert.False(loaded.Invalid);
        Assert.Equal(expected, loaded.Journal);
        Assert.Equal(writtenSha256, loaded.Sha256);
        Assert.Matches("^[0-9A-F]{64}$", loaded.Sha256);
        DiagnosticHyperBoostOwnershipJournal diagnostics =
            ServiceControlRuntime.CreateHyperBoostOwnershipJournalDiagnostics(loaded);
        Assert.True(diagnostics.Exists);
        Assert.True(diagnostics.Valid);
        Assert.Equal(state.ToString(), diagnostics.State);
        Assert.Equal(PerformancePreset.Performance, diagnostics.BaseMode);
        Assert.Equal(
            expected.RestoreRetryDisposition.ToString(),
            diagnostics.RestoreRetryDisposition);
        Assert.Equal(
            expected.RestoreRetryTarget.ToString(),
            diagnostics.RestoreRetryTarget);
        Assert.Equal(transitionId, diagnostics.TransitionId);
        Assert.Equal(loaded.Sha256, diagnostics.Sha256);
    }

    [Theory]
    [InlineData(PerformancePreset.BatterySaver)]
    [InlineData(PerformancePreset.BatteryBalanced)]
    [InlineData(PerformancePreset.Turbo)]
    [InlineData(PerformancePreset.MaximumPower)]
    [InlineData(PerformancePreset.Gaming)]
    [InlineData(PerformancePreset.Creator)]
    public async Task WriteAndLoad_RoundTripsAdmittedDestinationRestoreIntent(
        PerformancePreset restorePerformance)
    {
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        var store = new HyperBoostOwnershipJournalStore(path);
        var expected = new HyperBoostOwnershipJournal(
            HyperBoostOwnershipJournalState.RestorePending,
            PerformancePreset.Balanced,
            RequiresCoolingPad: false,
            new DateTimeOffset(2026, 8, 23, 12, 0, 0, TimeSpan.Zero))
        {
            RestoreIntent = new HyperBoostRestoreIntent(
                restorePerformance,
                CustomPerformance: null,
                GpuClockTuning: null,
                FanControlSettings.FromLegacy(FanMode.Automatic)),
            RecoveryBaseline = new HyperBoostRecoveryBaseline(
                restorePerformance,
                FanMode.Automatic,
                HyperBoostActive: false),
            RestoreRetryDisposition =
                HyperBoostRestoreRetryDisposition.DeferredPreSubmission,
            RestoreRetryTarget =
                HyperBoostRestoreRetryTarget.CurrentPowerDestination,
        };

        await store.WriteAsync(expected, CancellationToken.None);
        HyperBoostOwnershipJournalLoadResult loaded =
            await store.LoadAsync(CancellationToken.None);

        Assert.False(loaded.Invalid);
        Assert.Equal(expected, loaded.Journal);
    }

    // Level 4 is a stored Synapse level outside the named ones.
    [Theory]
    [InlineData(3)]
    [InlineData(4)]
    public async Task WriteAndLoad_KeepsTheUnofferedPairInTheRecoveryBaseline(int cpu)
    {
        var store = new HyperBoostOwnershipJournalStore(Path.Combine(directory, "unoffered.json"));
        var expected = new HyperBoostOwnershipJournal(HyperBoostOwnershipJournalState.RestorePending,
            PerformancePreset.Balanced, RequiresCoolingPad: false, DateTimeOffset.UtcNow)
        {
            RecoveryBaseline = new HyperBoostRecoveryBaseline(PerformancePreset.Custom, FanMode.Automatic,
                HyperBoostActive: false,
                UnofferedCustomPerformance: new((CustomPerformanceLevel)cpu, CustomPerformanceLevel.High)),
        };

        await store.WriteAsync(expected, CancellationToken.None);
        HyperBoostOwnershipJournalLoadResult loaded = await store.LoadAsync(CancellationToken.None);

        Assert.False(loaded.Invalid);
        Assert.Equal(expected, loaded.Journal);
    }

    // The recorded pair belongs to Custom without offered levels.
    [Theory]
    [InlineData(PerformancePreset.Balanced, false)]
    [InlineData(PerformancePreset.Custom, true)]
    public async Task Load_ContradictoryUnofferedPairFailsClosed(PerformancePreset performance, bool offeredLevels)
    {
        string path = Path.Combine(directory, "contradictory.json");
        var store = new HyperBoostOwnershipJournalStore(path);
        await store.WriteAsync(new HyperBoostOwnershipJournal(HyperBoostOwnershipJournalState.RestorePending,
            PerformancePreset.Balanced, RequiresCoolingPad: false, DateTimeOffset.UtcNow)
        {
            RecoveryBaseline = new HyperBoostRecoveryBaseline(PerformancePreset.Custom, FanMode.Automatic,
                HyperBoostActive: false,
                UnofferedCustomPerformance: new(CustomPerformanceLevel.Boost, CustomPerformanceLevel.High)),
        }, CancellationToken.None);
        JsonNode document = JsonNode.Parse(await File.ReadAllTextAsync(path))!;
        JsonNode baseline = document["recoveryBaseline"]!;
        JsonNode pair = baseline["unofferedCustomPerformance"]!;
        baseline["performance"] = (int)performance;
        if (offeredLevels)
        {
            baseline["customPerformance"] = JsonNode.Parse(
                $$"""{"cpu":{{pair["cpu"]!.ToJsonString()}},"gpu":{{pair["gpu"]!.ToJsonString()}}}""");
        }
        await File.WriteAllTextAsync(path, document.ToJsonString());

        HyperBoostOwnershipJournalLoadResult loaded = await store.LoadAsync(CancellationToken.None);

        Assert.True(loaded.Invalid);
        Assert.Null(loaded.Journal);
    }

    [Fact]
    public async Task Load_SchemaSevenRetainsLegacyFullPowerOriginAndTransitionId()
    {
        Directory.CreateDirectory(directory);
        string path = Path.Combine(directory, "legacy-source.json");
        Guid transitionId = Guid.NewGuid();
        var document = new HyperBoostOwnershipJournalDocument(7,
            HyperBoostOwnershipJournalState.OwnedConfirmed, PerformancePreset.Balanced,
            DateTimeOffset.UtcNow, RequiresCoolingPad: false,
            RestorePerformance: PerformancePreset.Silent,
            RestoreFanControl: FanControlSettings.Default, TransitionId: transitionId);
        await File.WriteAllTextAsync(path, JsonSerializer.Serialize(document,
            new JsonSerializerOptions(JsonSerializerDefaults.Web)));

        HyperBoostOwnershipJournalLoadResult loaded = await new HyperBoostOwnershipJournalStore(path)
            .LoadAsync(CancellationToken.None);

        Assert.False(loaded.Invalid);
        Assert.Equal(PowerSource.PluggedIn, loaded.Journal?.RestorePowerSource);
        Assert.Equal(transitionId, loaded.Journal?.TransitionId);
    }

    [Theory]
    [InlineData(PerformancePreset.Balanced)]
    [InlineData(PerformancePreset.BatteryBalanced)]
    public async Task Load_SchemaSevenPendingRestoreRequiresCurrentDestination(PerformancePreset restore)
    {
        Directory.CreateDirectory(directory);
        string path = Path.Combine(directory, "legacy-pending-source.json");
        var document = new HyperBoostOwnershipJournalDocument(7,
            HyperBoostOwnershipJournalState.RestorePending, PerformancePreset.Balanced,
            DateTimeOffset.UtcNow, RequiresCoolingPad: false,
            RestorePerformance: restore, RestoreFanControl: FanControlSettings.Default);
        await File.WriteAllTextAsync(path, JsonSerializer.Serialize(document,
            new JsonSerializerOptions(JsonSerializerDefaults.Web)));

        HyperBoostOwnershipJournalLoadResult loaded = await new HyperBoostOwnershipJournalStore(path)
            .LoadAsync(CancellationToken.None);

        Assert.False(loaded.Invalid);
        Assert.Equal(restore, loaded.Journal?.RestoreIntent.Performance);
        Assert.True(loaded.Journal?.RestoreUsesCurrentPowerDestination);
    }

    [Theory]
    [InlineData(null)]
    [InlineData(PowerSource.ExternalUnknown)]
    [InlineData((PowerSource)99)]
    public async Task Load_CurrentSchemaRefusesMissingOrUnclassifiedRestoreSource(PowerSource? source)
    {
        Directory.CreateDirectory(directory);
        string path = Path.Combine(directory, "invalid-source.json");
        var document = new HyperBoostOwnershipJournalDocument(8,
            HyperBoostOwnershipJournalState.OwnedConfirmed, PerformancePreset.Balanced,
            DateTimeOffset.UtcNow, RequiresCoolingPad: false,
            RestorePerformance: PerformancePreset.Silent,
            RestoreFanControl: FanControlSettings.Default, RestorePowerSource: source);
        await File.WriteAllTextAsync(path, JsonSerializer.Serialize(document,
            new JsonSerializerOptions(JsonSerializerDefaults.Web)));

        HyperBoostOwnershipJournalLoadResult loaded = await new HyperBoostOwnershipJournalStore(path)
            .LoadAsync(CancellationToken.None);

        Assert.True(loaded.Invalid);
        Assert.Null(loaded.Journal);
    }

    [Fact]
    public async Task Load_SchemaFourDefaultsDeferredRetryDispositionToNone()
    {
        Directory.CreateDirectory(directory);
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        await File.WriteAllTextAsync(
            path,
            """
            {
              "schemaVersion": 4,
              "state": 2,
              "baseMode": 1,
              "requiresCoolingPad": false,
              "updatedAtUtc": "2026-08-27T12:00:00Z",
              "restorePerformance": 3,
              "restoreFanControl": {
                "mode": 0,
                "fixedSpeedRpm": 3700,
                "manualCurve": {
                  "cpu": [
                    { "temperatureCelsius": 40, "speedRpm": 2000 },
                    { "temperatureCelsius": 90, "speedRpm": 5400 }
                  ],
                  "gpu": [
                    { "temperatureCelsius": 35, "speedRpm": 2000 },
                    { "temperatureCelsius": 85, "speedRpm": 5400 }
                  ],
                  "useHigherTemperatureForBoth": true
                }
              },
              "recoveryBaseline": {
                "performance": 1,
                "fans": 0,
                "hyperBoostActive": false
              }
            }
            """,
            CancellationToken.None);
        var store = new HyperBoostOwnershipJournalStore(path);

        HyperBoostOwnershipJournalLoadResult loaded =
            await store.LoadAsync(CancellationToken.None);

        HyperBoostOwnershipJournal journal =
            Assert.IsType<HyperBoostOwnershipJournal>(loaded.Journal);
        Assert.False(loaded.Invalid);
        Assert.Equal(PerformancePreset.BatterySaver, journal.RestoreIntent.Performance);
        Assert.Equal(
            HyperBoostRestoreRetryDisposition.None,
            journal.RestoreRetryDisposition);
        Assert.Null(journal.TransitionId);
        Assert.NotNull(journal.RecoveryBaseline);
    }

    [Fact]
    public async Task Write_EmptyTransitionIdFailsClosed()
    {
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        var store = new HyperBoostOwnershipJournalStore(path);
        var journal = new HyperBoostOwnershipJournal(
            HyperBoostOwnershipJournalState.OwnedConfirmed,
            PerformancePreset.Balanced,
            RequiresCoolingPad: false,
            DateTimeOffset.UtcNow)
        {
            TransitionId = Guid.Empty,
        };

        await Assert.ThrowsAsync<ArgumentException>(() => store.WriteAsync(
            journal,
            CancellationToken.None));

        Assert.False(File.Exists(path));
    }

    [Fact]
    public async Task Load_SchemaSixDefaultsTransitionIdToNull()
    {
        Directory.CreateDirectory(directory);
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        var document = new HyperBoostOwnershipJournalDocument(
            SchemaVersion: 6,
            State: HyperBoostOwnershipJournalState.OwnedConfirmed,
            BaseMode: PerformancePreset.Balanced,
            UpdatedAtUtc: new DateTimeOffset(
                2026,
                8,
                31,
                12,
                0,
                0,
                TimeSpan.Zero),
            RequiresCoolingPad: false,
            RestorePerformance: PerformancePreset.Balanced,
            RestoreFanControl: FanControlSettings.FromLegacy(FanMode.Automatic),
            RestoreRetryDisposition: HyperBoostRestoreRetryDisposition.None,
            RestoreRetryTarget: HyperBoostRestoreRetryTarget.None);
        await File.WriteAllTextAsync(
            path,
            JsonSerializer.Serialize(
                document,
                new JsonSerializerOptions(JsonSerializerDefaults.Web)),
            CancellationToken.None);
        var store = new HyperBoostOwnershipJournalStore(path);

        HyperBoostOwnershipJournalLoadResult loaded =
            await store.LoadAsync(CancellationToken.None);

        HyperBoostOwnershipJournal journal =
            Assert.IsType<HyperBoostOwnershipJournal>(loaded.Journal);
        Assert.False(loaded.Invalid);
        Assert.Null(journal.TransitionId);
    }

    [Fact]
    public async Task WriteAndLoad_CurrentRestorePendingWithoutBaselineAllowsExplicitCapture()
    {
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        var store = new HyperBoostOwnershipJournalStore(path);
        var expected = new HyperBoostOwnershipJournal(
            HyperBoostOwnershipJournalState.RestorePending,
            PerformancePreset.Balanced,
            RequiresCoolingPad: false,
            new DateTimeOffset(2026, 8, 26, 12, 0, 0, TimeSpan.Zero))
        {
            RestoreIntent = new HyperBoostRestoreIntent(
                PerformancePreset.Performance,
                CustomPerformance: null,
                GpuClockTuning: null,
                new FanControlSettings(
                    FanMode.Fixed,
                    3200,
                    ManualFanCurve.Default)),
        };

        await store.WriteAsync(expected, CancellationToken.None);
        HyperBoostOwnershipJournalLoadResult loaded =
            await store.LoadAsync(CancellationToken.None);

        Assert.False(loaded.Invalid);
        Assert.Equal(expected, loaded.Journal);
        Assert.True(loaded.AllowsExplicitRecoveryBaselineCapture);
    }

    [Fact]
    public async Task WriteAndLoad_TurboBaseRoundTrips()
    {
        // RZ09-0510 enters HyperBoost from Turbo (raw 1), its default AC mode.
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        var store = new HyperBoostOwnershipJournalStore(path);
        var expected = new HyperBoostOwnershipJournal(
            HyperBoostOwnershipJournalState.OwnedConfirmed,
            PerformancePreset.Turbo,
            RequiresCoolingPad: true,
            new DateTimeOffset(2026, 11, 20, 12, 0, 0, TimeSpan.Zero))
        {
            RestoreIntent = new HyperBoostRestoreIntent(
                PerformancePreset.Turbo,
                CustomPerformance: null,
                GpuClockTuning: null,
                FanControlSettings.FromLegacy(FanMode.Automatic)),
            TransitionId = Guid.NewGuid(),
        };

        await store.WriteAsync(expected, CancellationToken.None);
        HyperBoostOwnershipJournalLoadResult loaded =
            await store.LoadAsync(CancellationToken.None);

        Assert.False(loaded.Invalid);
        Assert.Equal(expected, loaded.Journal);
    }

    [Fact]
    public async Task WriteAndLoad_CurrentCustomRestorePendingWithoutBaselineAllowsExplicitCapture()
    {
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        var store = new HyperBoostOwnershipJournalStore(path);
        var custom = new CustomPerformanceSettings(
            CustomPerformanceLevel.Medium,
            CustomPerformanceLevel.High);
        var expected = new HyperBoostOwnershipJournal(
            HyperBoostOwnershipJournalState.RestorePending,
            PerformancePreset.Custom,
            RequiresCoolingPad: false,
            new DateTimeOffset(2026, 10, 12, 12, 0, 0, TimeSpan.Zero))
        {
            RestoreIntent = new HyperBoostRestoreIntent(
                PerformancePreset.Custom,
                custom,
                GpuClockTuning: null,
                FanControlSettings.FromLegacy(FanMode.Automatic)),
            TransitionId = Guid.NewGuid(),
        };

        await store.WriteAsync(expected, CancellationToken.None);
        HyperBoostOwnershipJournalLoadResult loaded =
            await store.LoadAsync(CancellationToken.None);

        Assert.False(loaded.Invalid);
        Assert.Equal(expected, loaded.Journal);
        Assert.Null(loaded.Journal!.RecoveryBaseline);
        Assert.True(loaded.AllowsExplicitRecoveryBaselineCapture);
        Assert.Matches("^[0-9A-F]{64}$", loaded.Sha256);
    }

    [Fact]
    public async Task Load_MalformedJournalFailsClosedWithoutDeletingEvidence()
    {
        Directory.CreateDirectory(directory);
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        await File.WriteAllTextAsync(path, "{ not-json", CancellationToken.None);
        var store = new HyperBoostOwnershipJournalStore(path);

        HyperBoostOwnershipJournalLoadResult loaded =
            await store.LoadAsync(CancellationToken.None);

        Assert.True(loaded.Invalid);
        Assert.Null(loaded.Journal);
        Assert.Null(loaded.Sha256);
        Assert.True(File.Exists(path));
    }

    [Fact]
    public async Task Load_SchemaOneDefaultsToPadRequired()
    {
        Directory.CreateDirectory(directory);
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        await File.WriteAllTextAsync(
            path,
            """
            {
              "schemaVersion": 1,
              "state": 1,
              "baseMode": 1,
              "updatedAtUtc": "2026-08-11T12:00:00Z"
            }
            """,
            CancellationToken.None);
        var store = new HyperBoostOwnershipJournalStore(path);

        HyperBoostOwnershipJournalLoadResult loaded =
            await store.LoadAsync(CancellationToken.None);

        Assert.False(loaded.Invalid);
        Assert.True(Assert.IsType<HyperBoostOwnershipJournal>(loaded.Journal)
            .RequiresCoolingPad);
    }

    [Fact]
    public async Task Load_SchemaTwoDefaultsRestoreIntentToRecordedBaseMode()
    {
        Directory.CreateDirectory(directory);
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        await File.WriteAllTextAsync(
            path,
            """
            {
              "schemaVersion": 2,
              "state": 1,
              "baseMode": 2,
              "requiresCoolingPad": false,
              "updatedAtUtc": "2026-08-11T12:00:00Z"
            }
            """,
            CancellationToken.None);
        var store = new HyperBoostOwnershipJournalStore(path);

        HyperBoostOwnershipJournalLoadResult loaded =
            await store.LoadAsync(CancellationToken.None);

        HyperBoostOwnershipJournal journal =
            Assert.IsType<HyperBoostOwnershipJournal>(loaded.Journal);
        Assert.False(loaded.Invalid);
        Assert.Equal(PerformancePreset.Performance, journal.RestoreIntent.Performance);
        Assert.Equal(FanMode.Automatic, journal.RestoreIntent.FanControl.Mode);
    }

    [Fact]
    public async Task Load_SchemaThreeDefaultsRecoveryBaselineToNull()
    {
        Directory.CreateDirectory(directory);
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        await File.WriteAllTextAsync(
            path,
            """
            {
              "schemaVersion": 3,
              "state": 2,
              "baseMode": 1,
              "requiresCoolingPad": false,
              "updatedAtUtc": "2026-08-11T12:00:00Z",
              "restorePerformance": 2,
              "restoreFanControl": {
                "mode": 1,
                "fixedSpeedRpm": 3200,
                "manualCurve": {
                  "cpu": [
                    { "temperatureCelsius": 40, "speedRpm": 2000 },
                    { "temperatureCelsius": 90, "speedRpm": 5400 }
                  ],
                  "gpu": [
                    { "temperatureCelsius": 35, "speedRpm": 2000 },
                    { "temperatureCelsius": 85, "speedRpm": 5400 }
                  ],
                  "useHigherTemperatureForBoth": true
                }
              }
            }
            """,
            CancellationToken.None);
        var store = new HyperBoostOwnershipJournalStore(path);

        HyperBoostOwnershipJournalLoadResult loaded =
            await store.LoadAsync(CancellationToken.None);

        HyperBoostOwnershipJournal journal =
            Assert.IsType<HyperBoostOwnershipJournal>(loaded.Journal);
        Assert.False(loaded.Invalid);
        Assert.Null(journal.RecoveryBaseline);
        Assert.True(loaded.AllowsExplicitRecoveryBaselineCapture);
    }

    [Fact]
    public async Task Load_RecoveryBaselineOnOwnedJournalFailsClosed()
    {
        Directory.CreateDirectory(directory);
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        await File.WriteAllTextAsync(
            path,
            """
            {
              "schemaVersion": 4,
              "state": 1,
              "baseMode": 1,
              "requiresCoolingPad": false,
              "updatedAtUtc": "2026-08-11T12:00:00Z",
              "restorePerformance": 2,
              "restoreFanControl": {
                "mode": 0,
                "fixedSpeedRpm": 3700,
                "manualCurve": {
                  "cpu": [
                    { "temperatureCelsius": 40, "speedRpm": 2000 },
                    { "temperatureCelsius": 90, "speedRpm": 5400 }
                  ],
                  "gpu": [
                    { "temperatureCelsius": 35, "speedRpm": 2000 },
                    { "temperatureCelsius": 85, "speedRpm": 5400 }
                  ],
                  "useHigherTemperatureForBoth": true
                }
              },
              "recoveryBaseline": {
                "performance": null,
                "fans": 3,
                "hyperBoostActive": false
              }
            }
            """,
            CancellationToken.None);
        var store = new HyperBoostOwnershipJournalStore(path);

        HyperBoostOwnershipJournalLoadResult loaded =
            await store.LoadAsync(CancellationToken.None);

        Assert.True(loaded.Invalid);
        Assert.Null(loaded.Journal);
        Assert.True(File.Exists(path));
    }

    [Fact]
    public async Task Load_SchemaFiveDeferredRetryWithoutTargetFailsClosed()
    {
        Directory.CreateDirectory(directory);
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        await File.WriteAllTextAsync(
            path,
            """
            {
              "schemaVersion": 5,
              "state": 2,
              "baseMode": 1,
              "requiresCoolingPad": false,
              "updatedAtUtc": "2026-08-27T12:00:00Z",
              "restorePerformance": 3,
              "restoreFanControl": {
                "mode": 0,
                "fixedSpeedRpm": 3700,
                "manualCurve": {
                  "cpu": [
                    { "temperatureCelsius": 40, "speedRpm": 2000 },
                    { "temperatureCelsius": 90, "speedRpm": 5400 }
                  ],
                  "gpu": [
                    { "temperatureCelsius": 35, "speedRpm": 2000 },
                    { "temperatureCelsius": 85, "speedRpm": 5400 }
                  ],
                  "useHigherTemperatureForBoth": true
                }
              },
              "recoveryBaseline": {
                "performance": 1,
                "fans": 0,
                "hyperBoostActive": false
              },
              "restoreRetryDisposition": 1
            }
            """,
            CancellationToken.None);
        var store = new HyperBoostOwnershipJournalStore(path);

        HyperBoostOwnershipJournalLoadResult loaded =
            await store.LoadAsync(CancellationToken.None);

        Assert.True(loaded.Invalid);
        Assert.Null(loaded.Journal);
        Assert.True(File.Exists(path));
    }

    [Theory]
    [InlineData(0, 1, "2026-08-11T12:00:00Z")]
    [InlineData(1, 99, "2026-08-11T12:00:00Z")]
    [InlineData(1, 1, "0001-01-01T00:00:00Z")]
    public async Task Load_InvalidSemanticDocumentFailsClosed(
        int schemaVersion,
        int state,
        string updatedAtUtc)
    {
        Directory.CreateDirectory(directory);
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        string json = $$"""
            {
              "schemaVersion": {{schemaVersion}},
              "state": {{state}},
              "baseMode": 1,
              "requiresCoolingPad": true,
              "updatedAtUtc": "{{updatedAtUtc}}"
            }
            """;
        await File.WriteAllTextAsync(path, json, CancellationToken.None);
        var store = new HyperBoostOwnershipJournalStore(path);

        HyperBoostOwnershipJournalLoadResult loaded =
            await store.LoadAsync(CancellationToken.None);

        Assert.True(loaded.Invalid);
        Assert.Null(loaded.Journal);
    }

    [Fact]
    public async Task ConditionalReplaceAndClear_RequireExactCurrentHash()
    {
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        var store = new HyperBoostOwnershipJournalStore(path);
        var original = new HyperBoostOwnershipJournal(
            HyperBoostOwnershipJournalState.RestorePending,
            PerformancePreset.Balanced,
            RequiresCoolingPad: false,
            new DateTimeOffset(2026, 8, 29, 12, 0, 0, TimeSpan.Zero))
        {
            RestoreIntent = HyperBoostRestoreIntent.BalancedAutomatic,
        };
        var replacement = original with
        {
            UpdatedAtUtc = original.UpdatedAtUtc.AddMinutes(1),
            RecoveryBaseline = new HyperBoostRecoveryBaseline(
                PerformancePreset.Balanced,
                FanMode.Automatic,
                HyperBoostActive: false),
        };
        await store.WriteAsync(original, CancellationToken.None);
        HyperBoostOwnershipJournalLoadResult loaded =
            await store.LoadAsync(CancellationToken.None);

        HyperBoostOwnershipJournalMutationResult replaced =
            await store.TryReplaceAsync(
                original,
                loaded.Sha256,
                replacement,
                CancellationToken.None);
        HyperBoostOwnershipJournalLoadResult afterReplace =
            await store.LoadAsync(CancellationToken.None);
        bool cleared = await store.TryClearAsync(
            replacement,
            replaced.Sha256,
            CancellationToken.None);

        Assert.True(replaced.Applied);
        Assert.Matches("^[0-9A-F]{64}$", replaced.Sha256);
        Assert.Equal(replacement, afterReplace.Journal);
        Assert.Equal(replaced.Sha256, afterReplace.Sha256);
        Assert.True(cleared);
        Assert.False(File.Exists(path));
    }

    [Fact]
    public async Task ConditionalMutation_StaleHashPreservesNewerJournal()
    {
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        var store = new HyperBoostOwnershipJournalStore(path);
        var original = new HyperBoostOwnershipJournal(
            HyperBoostOwnershipJournalState.RestorePending,
            PerformancePreset.Balanced,
            RequiresCoolingPad: false,
            new DateTimeOffset(2026, 8, 29, 12, 0, 0, TimeSpan.Zero))
        {
            RestoreIntent = HyperBoostRestoreIntent.BalancedAutomatic,
        };
        var newer = original with
        {
            UpdatedAtUtc = original.UpdatedAtUtc.AddMinutes(1),
        };
        var attemptedReplacement = original with
        {
            UpdatedAtUtc = original.UpdatedAtUtc.AddMinutes(2),
        };
        await store.WriteAsync(original, CancellationToken.None);
        HyperBoostOwnershipJournalLoadResult stale =
            await store.LoadAsync(CancellationToken.None);
        await store.WriteAsync(newer, CancellationToken.None);

        HyperBoostOwnershipJournalMutationResult replaced =
            await store.TryReplaceAsync(
                original,
                stale.Sha256,
                attemptedReplacement,
                CancellationToken.None);
        bool cleared = await store.TryClearAsync(
            original,
            stale.Sha256,
            CancellationToken.None);
        HyperBoostOwnershipJournalLoadResult preserved =
            await store.LoadAsync(CancellationToken.None);

        Assert.False(replaced.Applied);
        Assert.False(cleared);
        Assert.Equal(newer, preserved.Journal);
        Assert.True(File.Exists(path));
    }

    [Fact]
    public async Task Clear_RemovesJournalAndReturnsEmptyState()
    {
        string path = Path.Combine(directory, "hyperboost-ownership.json");
        var store = new HyperBoostOwnershipJournalStore(path);
        await store.WriteAsync(
            new HyperBoostOwnershipJournal(
                HyperBoostOwnershipJournalState.OwnedConfirmed,
                PerformancePreset.Balanced,
                DateTimeOffset.UtcNow),
            CancellationToken.None);

        await store.ClearAsync(CancellationToken.None);
        HyperBoostOwnershipJournalLoadResult loaded =
            await store.LoadAsync(CancellationToken.None);

        Assert.False(loaded.Invalid);
        Assert.Null(loaded.Journal);
        Assert.False(File.Exists(path));
    }

    public void Dispose()
    {
        if (Directory.Exists(directory))
        {
            Directory.Delete(directory, recursive: true);
        }
    }
}
