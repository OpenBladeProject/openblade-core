---
title: Two unknown Custom level reads are not proof that nothing changed
author: Jack
date: 2026-12-23
branch: fix/rz09-0330-cpu-boost
cost: { minutes: 23, tokens: 315948 }
touches:
  - CHANGELOG.md
  - docs/experimental-blade-support.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/zh-CN/experimental-blade-support.md
  - evidence/source-reviewed-blades/2026-12-22-custom-levels-by-model.json
  - evidence/source-reviewed-blades/2026-12-22-custom-stored-levels.json
  - src/OpenBlade.Protocol/ExperimentalBladePort.Custom.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.cs
  - tests/OpenBlade.Protocol.Tests/ProductionBatteryPortTests.cs
  - tests/OpenBlade.Protocol.Tests/SourceReviewedBladeModelTests.CustomStoredLevels.cs
---

## Decided
PR 1106 leaves four service comparisons as they are, because none causes an unsafe write: ControlCoordinator.PerformanceStateMatches, ConfirmedStateMatchesHyperBoostRecoveryBaseline, the waiting mode choice in ConfirmedStateDriftTracker, and the unknown-level case in ThermalConvergenceClassifier. They belong in one follow-up in src/OpenBlade.Service.

## Tried and ruled out
Treating null CustomPerformance on both sides as equal. After a lost acknowledgement, Boost/High can become High/High; both read as unknown, so the service reports that nothing was written.

## Watch out
The validated port has no level planner, so its first level write can land on High/High before the second one reaches the requested pair. RZ09-0328 also does not offer High/High. Manual fans on RZ09-0528 and RZ09-0581 need known levels, and releasing them at unknown levels goes through Balanced.
