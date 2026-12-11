---
title: Fan Stop admission must judge the block after its own classification
author: Jack
date: 2026-12-11
branch: fix/fan-stop-power-block-fence
cost: { minutes: 30, tokens: 71016 }
touches:
  - src/OpenBlade.Service/ServiceControlRuntime.FanStop.cs
  - src/OpenBlade.Service/ServiceControlRuntime.UnclassifiedExternalPower.cs
  - src/OpenBlade.Service/ServiceControlRuntime.cs
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.GuardianPowerClassificationBlock.cs
  - CHANGELOG.md
  - Directory.Build.props
  - tests/OpenBlade.Service.Tests/GuardianFanStopBackendTests.cs
---

## Decided
- PR 1068 (issue 1052): Fan Stop service admission (ReadFanStopServiceAdmissionAsync) treats a power-only WritesBlocked as resolved but refuses entry via PowerKnown=false. The block is judged AFTER the admission's own ResolveCurrentPowerSourceAsync, via CapturePublishedWriteBlockOwnership, which reads GetStatus() and powerOnlyWriteBlockRevision together under statusPublishGate.
- The unmapped-known-reply diagnostic (e.g. Battery while Windows reports AC) returns before the Recovered/reset branch so it records once per run of such replies.

## Tried and ruled out
- First version classified the snapshot captured before the in-admission classification. Fable review refuted it: that classification republishes the block (observation message vs classifier message, or unknown-reply flip), the revision moves, the stale snapshot reads as a non-power block, and Fan Stop still fences. The PluggedIn-retained test passed only because RetainedPowerSource escapes the revision check.

## Watch out
- NonPowerClassificationWriteBlock depends on snapshot Revision matching the live tracker; any snapshot held across an await or a publish can misclassify. Read both under statusPublishGate.
- Still open (pre-existing, same deadlock class): an untracked block such as "No verified supported device is available." during a device-probe failure fences Fan Stop, and ObserveAsync then returns early forever.
- Tests that start from a retained PluggedIn source do not exercise the cold-boot/battery replug path; start from Battery.
