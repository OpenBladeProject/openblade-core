---
title: "Fan Stop fence: only write-uncertainty owners fence (#1052)"
author: Jack
date: 2026-12-11
branch: fix/fan-stop-power-block-fence
cost: { minutes: 45, tokens: 352143 }
touches:
  - CHANGELOG.md
  - src/OpenBlade.Service/FanStopController.cs
  - src/OpenBlade.Service/ServiceControlRuntime.FanStop.cs
  - src/OpenBlade.Service/ServiceControlRuntime.UnclassifiedExternalPower.cs
  - src/OpenBlade.Service/ServiceControlRuntime.cs
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.GuardianPowerClassificationBlock.cs
---

## Decided
- In `ReadFanStopServiceAdmissionAsync` (non-delegated), `TransactionResolved` is false only for write-uncertainty owners: `HasWriteUncertaintyOwner` (HyperBoost ownership/journal/restore/indeterminate intents, experimental write pause, pending confirmations, laptop reconciliation, unexpected-exit deferral) plus `UnconfirmedWrites`. Every other block (unclassified adapter, failed reads, `retainedNonPowerWriteBlock`, lost device) sets the new `FanStopAdmission.WritesOpen` false, which keeps `CanWrite`, `CanStop` and `CanReturnToAutomatic` false without fencing.
- The delegated path is unchanged: there, any `WritesBlocked` still makes the transaction unresolved.
- The unchanged-source branch of `RefreshPowerSourceClassificationAsync` now keeps the block when `!DeviceVerified`.

## Tried and ruled out
- Fencing on any untracked block: `FanStopController` fences are sticky, and a fence makes `HandleGuardianPowerBoundaryAsync` return true and `ObserveAsync` exit early, so nothing can end the block until restart.
- Overloading `PowerKnown` with non-power blocks: it worked, but it hid the reason. `FanStopAdmission` is in-process only, so adding a defaulted field changes no IPC.

## Watch out
- Not fencing never widens write authority. The guardian's Stop submission still requires a live `!WritesBlocked` through `FanStopCommandAdmitted`.
- A pending confirmation during a maintenance tick still fences permanently. That was already true on main and is left as is.
