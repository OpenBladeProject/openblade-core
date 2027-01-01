---
title: Native mutation requests finish after a client disconnects
author: Jack
date: 2026-11-29
branch: fix/native-writers-finish-on-disconnect
touches:
  - docs/windows-rust-development-service.md
  - "tools/openblade-windows-host/src/windows/scm/installed/readiness.rs#serve_mutation"
  - tools/openblade-windows-host/src/windows/scm/installed/one_shot_mutation.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/disconnect.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/mutation.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/lighting_override.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/request_triggers.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/thermal_reapply.rs
---

## Decided
- Every native mutation request now runs to its own deadline or completion after its client disconnects (`readiness::serve_mutation`), as managed runs every handler on the listener token (NamedPipeControlServer.cs 401). The shared fix is removing the `stream.read` probe race, not a per-writer patch: the request future stays inside the connection task, so Stop's `JoinSet::shutdown` still aborts it and its bound is unchanged. `readiness::completes` (one-shot only) is gone.
- A fatal admission failure from a disconnected request now stops the Service as for a connected client. `correction_disconnected_first_intent_fatal_precedes_later_owner_loss` asserts the request itself returns the FirstIntent fatal.
- Observations and the diagnostic export still end at a disconnect, where managed's run on; neither stores intent. Recorded in docs, left as is.

## Tried and ruled out
- Spawning the request as a detached `spawn_local` task: it outlives Stop's connection abort and keeps writing (mutant M2: `stop_ends_a_disconnected_request_within_its_budget` sees 2 writes). Keep the request in the connection task.

## Watch out
- A test that holds a job and then disconnects no longer sees the server return at the disconnect: release the hold before awaiting the server, or the request waits for its own deadline (a 6 s pass that hides the hang).
- `remember_lighting` writes `battery-preferences.json` (`preferences.lastKnownLighting`), not profiles.json, and only with `service-profiles-v1`.
- The real serve loop's origin tick runs `process_power_source` and the keyboard step, so a Stop test through `Ports::drive` is lane-dependent; the disconnect Stop test emulates `serve_connections`' order (origin stop, `JoinSet::shutdown`, `drain_by`).
