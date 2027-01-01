---
title: "Load-proof native host tests: held clocks, seal injections, lane stalls"
author: Jack
date: 2026-12-23
branch: fix/native-load-proof-tests
touches:
  - tools/openblade-windows-host/src/windows/scm/installed/owner_seal_journal_tests.rs
  - tools/openblade-windows-host/src/windows/scm/installed/owner_seal_tests.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/fan_stop_guardian_automatic.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/gpu_tuning_restore.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/hyperboost_in_flight.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/mutation.rs
  - tools/openblade-windows-host/src/windows/scm/installed/status_source_tests.rs
---

## Decided
- A test that injects at a sealed-history `history_boundary` stage asserts the stage was reached (`end_injecting` in owner_seal_tests.rs) and reruns under `undisturbed` only when another program held a file of the seal. `Store::injected` already gives a 60 s fold budget; the per-file holder bound (1 s, product) is what load can still exhaust.
- A test that must outlast a lane call budget releases the held query from `on_mutation_retired`, not after a fixed sleep.
- A drain that must not spend its deadline on the host's clock runs inside `frozen(&rig.port, ..)`; a held write alone does not freeze it when the rig already parks nothing at entry.

## Tried and ruled out
- Raising the fold budget: it was already 60 s.
- `a_tick_getter_finishing_before_its_job_deadline_resolves_the_entry` was already made load-proof (paused job clock and frozen tick).

## Watch out
- Proving the drain test: making the HyperBoost exit join in mailbox_read.rs return early makes `a_stop_that_drops_the_tick_still_waits_for_the_exit` fail.
