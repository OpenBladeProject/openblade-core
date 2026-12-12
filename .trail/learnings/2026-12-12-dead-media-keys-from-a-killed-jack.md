---
title: Dead media keys from a killed startup stall after a stall rearm
author: Jack
date: 2026-12-12
branch: claude/heuristic-haibt-4c2234
cost: { minutes: 2, tokens: 175781 }
---

## Decided
Dead media keys on RZ09-0581 at 2026-12-12T14:42:34Z (installed a1d83ea2, supervisor pid 19104) were a fifth latch path. After 6.75 h idle in InputLoop the worker missed its 1.5 s heartbeat, was killed, and the supervisor rearmed correctly (IsCleanStall, 14:42:18). The rearmed worker then sent no heartbeat within the 10 s StartupHeartbeatBudget (Started=False, WorkerStage=None, HooksSet=0) and was killed (exit -1). IsKilledStall and IsCleanStall both admit only HeartbeatTimeoutFailure(started: true), so the startup stall fell through to RecoveryRequired (WorkerReason=None, cause Stage=WorkerStartup). Reconciliation itself succeeded and the journal has BaselineHooks=[], so an explicit retry (switch function-row handling away from Razer driver and back) releases it.
Before its first heartbeat (SnapTapDriverLoop.cs:111) the worker only runs admission, opens the transport and builds output; hooks and output start after WaitingForRelease. A killed startup stall therefore has less uncertain output than the InputLoop stalls already admitted.

## Tried and ruled out
No System events 06:30-06:50 local except a DCOM 10016; no Kernel-Power sleep record. No orphaned .snap-tap-*.tmp at 14:42, so this is not the lost-final-status path of 2026-12-11.

## Watch out
Suggested fix: let IsKilledStall (and the exit-0 Off path) also admit HeartbeatTimeoutFailure(started: false), under the same verified reconciliation, released-input check and shared 3-per-10-min stall-rearm budget. Tests at SnapTapDriverSupervisorTests.cs:277, 417-419, 452 and 463-464 currently assert the startup stall is NOT admitted, so the fix must flip them deliberately. A started=false worker that exits 0 with Off also ends supervision today (terminal Failed), not only the killed case.
