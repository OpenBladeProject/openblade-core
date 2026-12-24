---
title: "Native one-shot requests complete despite a disconnect, and the origin tick reconciles a paused record"
author: Jack
date: 2026-11-29
branch: feat/native-one-shot-laptop-controls
touches:
  - docs/windows-rust-development-service.md
  - tools/openblade-windows-host/src/discovery/hid_lease/performance/mutation_fixture.rs
  - tools/openblade-windows-host/src/windows/scm/installed/one_shot_mutation.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/mutation.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/one_shot.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/request_triggers_lifecycle.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/temporary_charge_release.rs
  - tools/openblade-windows-host/src/windows/scm/installed/status_source.rs
  - tools/openblade-windows-host/src/windows/scm/installed/thermal_mutation.rs
---

## Decided
- A one-shot request is not dropped when its client disconnects (`readiness::completes`), as managed runs every handler on the listener token (NamedPipeControlServer.cs 401). The request saves its completion after the setter itself, so a dropped write-only microphone indicator stayed pending forever with no getter. Every other mutation still drops at a disconnect; that shared question is a recorded follow-up in docs/windows-rust-development-service.md.
- `settle_orphan` now also saves the completion for an orphan whose job reached Acknowledged (write-only) or Read(value), through the same `complete` helper `execute` uses. A drop cancels a job still waiting on its setter, so in practice an orphan dropped mid-setter ends Submitted and stays unconfirmed; only a drop after the job (for example at Stop while the worker retires) reaches Acknowledged or Read.
- The origin tick reconciles a paused record for the console user (`Runtime::reconcile_paused`): at the first tick, then after the write epoch moves, at most every 15 s (`TICK_PACE`); an in-flight job retries at the pace without a move. It takes the gate with `try_lock`. The console probe and admission epoch cfgs now include the one-shot feature.
- Correction to the round-3 learning: managed's laptop-recovery observation ends with its own message (ServiceControlRuntime.cs 17938-17942), the recovery text or the pending message, not the observation's. Native now publishes it after the read (`StatusSource::finish_laptop_recovery`).

## Tried and ruled out
- Holding the setter (`State::one_shot_held`) and dropping the request does not reach the Acknowledged orphan: the drop cancels the job, which then records Submitted. Hold after the job with `on_mutation_retired` instead.
- Calling `battery_source_event` directly after `temporary_event_needed` returned true, with `pend` in between, is how the R7 race guard is killed; the tick alone cannot interleave them.

## Watch out
- A restarted rig has no publisher until its first `getStatus`, so `reconcile_paused_laptop_controls` returns None before it.
- `pend` pends control 0 (startup animation), whose getter is 0F/98, not Gaming Mode's 00/88.
