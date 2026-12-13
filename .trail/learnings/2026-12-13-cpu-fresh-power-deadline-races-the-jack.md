---
title: CPU fresh-power deadline races the curve observation timeout
author: Jack
date: 2026-12-13
branch: fix/cpu-classification-deadline-stage
cost: { minutes: 12, tokens: 198909 }
touches:
  - Directory.Build.props
  - src/OpenBlade.Service/ServiceControlRuntime.CpuTuning.cs
  - tests/OpenBlade.Service.Tests/CpuTuningRuntimeTests.cs
---

## Decided
- CurveObservationDeadlineCancelsFreshPowerButRetainsAnUnfinishedRead flaked because two 10 s timers race: the curve observation operation timeout (RecordObservationCancellation, which appends ActiveStageDetail) and the fresh power classification deadline in CpuFreshFullPower. When the classification deadline fired first, its reason named no stage.
- PR 1076 appends ActiveStageDetail to the classification-deadline reason so both orders name the retained adapter read. It changes diagnostic text only.

## Tried and ruled out
- Shortening the curve timeout in the test: CpuTuningController builds its curve transaction with no injectable operationTimeout, so that would need a production seam.

## Watch out
- This host has no Rust toolchain. To run Service tests locally, point OpenBladeNativePayloadDirectory at a scratch copy of another worktree's obj/native/Debug payload, set OpenBladeNativeDevelopmentBuild=false, and set productVersion in the copied provenance JSON to the current OpenBladeVersion (category 107 means a version mismatch).
