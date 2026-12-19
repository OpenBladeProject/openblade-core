---
title: "Native one-shot record: observation reconcile and pause re-arm"
author: Jack
date: 2026-11-29
branch: feat/native-one-shot-laptop-controls
---

## Decided
- A pending one-shot laptop-control record is read back at each observation (`Runtime::reconcile_observed`, called from `serve_observation` through `StatusSource::reconcile_laptop_controls`), as managed does at 17919-17922. One timed-out request no longer freezes every writer until another one-shot request.
- Work the pause parks re-arms on the pause clearing, which moves no write epoch: lifecycle causes carry `Pending::paused` and are due again once `laptop_control_pause()` reads clear (a level read each tick, like the GPU fence, rather than a generation); report debts stay owed for the next report; the temporary-charge cancel is not needed while paused (`temporary_event_needed` takes the mailbox).
- A request dropped mid-job keeps its job in `State::orphan`; `settle_orphan` reads it once the worker retires and restores the prior record for Unrecorded/Claimed/Rejected steps, as `execute` would have.
- The owned-Stop fan handback and HyperBoost lifecycle cleanup still run under a pending record. That is a declared difference (managed pauses both); the earlier "as in managed" claim was wrong.
- Display-brightness presses and refresh-rate changes check the record pause too (managed WritesBlocked, 3451-3459 and 4764-4778).

## Tried and ruled out
- A blocking `LaptopRecord::before` hook does not reach the in-flight reply: the mutate waits for the worker, so the request just takes as long as the hook. Use `mutation_open_fails` plus `mutation_worker_error` (the fixture now honours both) for a job that never started and whose worker stop stays unconfirmed.
- With the observation reconcile in place, the drain cache reset (M13) only matters when a writer drains a retired one-shot worker before it checks the pause, as the fan and battery writers do (`drain_active` before `write_pause`). Thermal does not drain first.

## Watch out
- The observation's own publication replaces the reconcile's message, as managed's does; assert the request-path `RECONCILED` message, not the observation's.
- `fan_unsettled` in the one-shot gate is kept for BlocksOrdinaryHardware parity, but every reachable unjoined fan job found so far has already journaled its row, so `write_pause` catches it first and the mutant survives.
