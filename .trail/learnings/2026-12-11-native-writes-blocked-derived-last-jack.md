---
title: "Native writesBlocked is assigned last from the status's own evidence"
author: Jack
date: 2026-12-11
branch: fix/native-writes-blocked
cost: { minutes: 120, tokens: 300000 }
touches:
  - tools/openblade-windows-host/src/service_status.rs
  - tools/openblade-windows-host/src/windows/scm/installed/mailbox_read.rs
  - tools/openblade-windows-host/src/windows/scm/installed/thermal_mutation.rs
  - tools/openblade-windows-host/src/windows/scm/installed/battery_mutation.rs
---

## Decided
- This supersedes "Native writesBlocked is one fold, never write authority". A fold that only ORs cannot work while earlier stages force true: `without_private_policy` forced it, so after the first write every healthy status reported blocked. `Snapshot::with_derived_writes_blocked` now assigns the flag, and `ReadSource::derive_writes_blocked` applies it after the last projection in `project_beside_thermal` and on the battery publications. `without_private_policy`, the rebase and `with_mailbox_read` no longer set it.
- Forced true stays only where the status is not a healthy read for this caller: the initial and retained or unavailable statuses, `redact_private`, `private_policy_unavailable`, `inactive_mutation`. The fold also derives the last two from `caller_denied` and `private_unavailable`.
- Saved-store evidence reaches the fold as Snapshot fields the retained policies set: `thermal_write_pending` and `hyperboost_owned` (thermal policy, `Storage::pending`, `owns_hyperboost`), `battery_write_pending` (battery policy). Owned HyperBoost on `activePowerSource` 3 blocks with or without AC presence.
- A composition without `service-thermal-mutation-v1` has no writer, so `with_mailbox_read` leaves its read blocked.

## Tried and ruled out
- Routing battery publications through `project_beside_thermal`: it re-applies the battery policy over an update that already carries its own intent. They take only the derivation.
- Asserting the first-read publication open: publications at rest are retained and carry no read witness, so they stay blocked. Only a status with a fresh read opens.

## Watch out
- The saved row stays pending after a read-only readback, where managed clears its unconfirmed write, so the flag outlasts managed's after an unresolved submission. The power-only vectors' `recovered` row is pinned as that deviation.
- A battery publication reuses the latest status's pending evidence until the next status refreshes it.
