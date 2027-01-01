---
title: "Native writesBlocked reads one write fence registered on the Reader"
author: Jack
date: 2026-12-11
branch: fix/native-writes-blocked
cost: { minutes: 90, tokens: 250000 }
touches:
  - tools/openblade-windows-host/src/windows/scm/installed/mailbox_read.rs
  - tools/openblade-windows-host/src/windows/scm/installed/thermal_mutation.rs
  - tools/openblade-windows-host/src/service_status.rs
---

## Decided
- This supersedes "assigned last from the status's own evidence" for where the saved-store evidence comes from. Closure-carried evidence (thermal and battery policies) missed the fan closure and a restarted Service, because requests refuse at `write_pause` before they retain a closure. `Runtime::retain_write_fence` registers one probe on the `ReadSource` at composition, like `retain_public_status`; `ReadSource::derive_writes_blocked` folds `!settled() || fence()` and owned HyperBoost on power 3 from it.
- The probe answers from the cached store (`Runtime::captured`, now compiled in every thermal build). Before the first capture it reads the durable journal composition already reads (`journal_read_release(false)`, `rows_with_owners`, `settled`), so a restart over a pending row blocks from the first status. An unreadable journal blocks.
- Test rigs bind their journal files always, so a non-restarted rig reads an empty journal; the unreadable-journal seed test restarts with scripted failures instead.

## Tried and ruled out
- Per-closure evidence (`with_thermal_write_evidence`, `with_battery_write_evidence`): removed.
- A test that flips the flag through `publish_battery_update` or the inline battery result: a retained publication at rest never carries a fresh read witness and so already reports the flag set, so the two battery derive calls are unobservable in the harness (mutants removing them survive). They stay as the single fold applied after the last projection.

## Watch out
- Fail-closed on an unreadable journal means any custody stub without `journal_read_release` reports every status blocked; give it an `Ok(None)`.
