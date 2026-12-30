---
title: Load-proof drains beside a stalled status observer
author: Jack
date: 2026-12-24
branch: fix/native-load-proof-tests
touches:
  - tools/openblade-windows-host/src/windows/scm/installed/owner_seal_tests.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/fan_curve_loop.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/hyperboost_cleanup.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/unclassified_external.rs
  - tools/openblade-windows-host/src/windows/scm/installed/status_source_tests.rs
---

## Decided
- A drain in a rig test goes through `Rig::drain` or `Rig::held`; a direct `source.drain()` spends the production deadline on the host's clock.
- Beside a status observer that never returns, neither `held` nor `frozen` moves the clock (its thread is counted as a job thread), so `stop_under_a_held_observer` advances the frozen clock itself while no other job thread runs.
- A metadata probe answered past `REFRESH_BUDGET` is no probe, so presence tests ask again until the status carries a power source.

## Tried and ruled out
- `Rig::held` around that drain: it waits for the stalled thread and times out at HANG_GUARD.
- Jumping the clock to the drain's deadline once ownership reads cleared: the exit still had work, and the Stop reported an unresolved submission.

## Watch out
- `stop_ends_a_requests_pad_scan_and_completes_its_cleanup` keeps the real clock on purpose: its subject is the production bound.
