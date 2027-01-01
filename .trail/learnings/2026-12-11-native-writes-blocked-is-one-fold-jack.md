---
title: "Native writesBlocked is one fold, never write authority"
author: Jack
date: 2026-12-11
branch: fix/native-writes-blocked
cost: { minutes: 150, tokens: 400000 }
touches:
  - tools/openblade-windows-host/src/service_status.rs
  - tools/openblade-windows-host/src/windows/scm/installed/mailbox_read.rs
  - tools/openblade-windows-host/src/windows/scm/installed/status_source.rs
  - tools/openblade-windows-host/src/windows/scm/installed/hyperboost_mutation.rs
---

## Decided
- `Snapshot::with_derived_writes_blocked` is the one fold, applied first in `ReadSource::project_beside_thermal`; the one-shot and Fan Stop blocks OR in after it. It only adds blocks. `with_mailbox_read` now sets false (the read blocks nothing); the metadata base is true, so a read status needs that explicit false.
- Power: native publishes 3 for every external source, so presence is Windows AC online (`StatusFields::external_power_present`, `with_external_power_presence`). `activePowerSource` 3 without presence blocks. Unknown versus AC is now a new status revision.
- HyperBoost: `HyperBoostStatus::journal_blocked` is `!journal_safe`, resolved like `restore_pending` (an unreadable journal keeps the last answer, else blocks).

## Tried and ruled out
- The replay hosts (`runtime.rs`, `fan_runtime.rs`, `battery_runtime.rs`, ipc85 `service-runtime.json`, Tray `RustReadOnlyHostTests`) compute their own `writesBlocked` as JSON; they are not the candidate Service and need no change. `power-only-release-vectors.json` records managed, so it did not change either.
- Origin loss and integrity loss make the test dispatcher error rather than reply, so the never-authority test uses `write_denied` and `fresh_refuse`.

## Watch out
- The durable journal row pause (`Storage::pending`) is not in the fold; it refuses writes with its own reason. Folding it needs a handle `ReadSource` does not have.
- `with_one_shot` pauses on a missing pending-record store, so a one-shot composition without one reports blocked on a healthy read.
