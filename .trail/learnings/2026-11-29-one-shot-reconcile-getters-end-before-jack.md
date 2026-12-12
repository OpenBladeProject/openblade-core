---
title: "One-shot reconcile getters end before their bound, and corrections to the tick-reconcile learning"
author: Jack
date: 2026-11-29
branch: feat/native-one-shot-laptop-controls
touches:
  - docs/windows-rust-development-service.md
  - tools/openblade-windows-host/src/windows/scm/installed/one_shot_mutation.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/one_shot.rs
---

## Decided
- A one-shot reconciliation's getter job ends `RETIRE_SLACK` (100 ms) before the reconciliation's deadline (`one_shot_mutation::reconcile`). The origin tick and an observation bound the whole reconciliation by that same deadline, so a getter that ran to it was always cut inside its own drain and stayed in flight, pausing writers with the in-flight message until a later tick.
- The tick clears its pace (`ticked`) in low power, so the first tick after a resume reconciles at once even if a tick spent the pace just before the suspend.
- Correction to the 2026-11-29 tick-reconcile learning: the Stop limit covers every microphone entry whose claim was saved (Claimed and Rejected included), not only an acknowledged one; such an indicator restarts unconfirmed.

## Tried and ruled out
- Correction to the same learning's "Tried and ruled out": a paused thermal write does not drain the held getter. `apply_locked` checks `write_pause` first and a raw `serve_connection` refuses it in about 19 ms. The hang came from `rig.set`, whose rig clock is held and does not advance while a port job thread runs. Serve the write through `exchange` (raw `serve_connection`) and decode it with `service_frame::read_payload`.
- Swapping `mutation_worker_error` to a fatal error after a job is left in flight does not reach the next retirement: the worker returns the error it stored at open. Inject the fatal through `integrity_lost_at` instead; the tick's second integrity check is the one in `ReadSource::settle_one_shot`.

## Watch out
- The tick's pace also needs an epoch move unless the last attempt left a job in flight: aging with `age_one_shot_tick` alone does not rearm it.
- `slow_one_shot_transfers` sets `one_shot_held` already released so the fixture runs on the real clock with `latency` per transfer; the driver then honours the job's deadline.
