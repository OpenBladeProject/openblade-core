---
title: "Native one-shot tick reconcile is bounded, skips low power, and drains its own dropped getter"
author: Jack
date: 2026-11-29
branch: feat/native-one-shot-laptop-controls
touches:
  - docs/windows-rust-development-service.md
  - tools/openblade-windows-host/src/windows/scm/installed/mailbox_read.rs
  - tools/openblade-windows-host/src/windows/scm/installed/one_shot_mutation.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/one_shot.rs
---

## Decided
- The origin tick's one-shot reconciliation (`Runtime::reconcile_paused`) is bounded as a whole by `timeout_at(now + FRAME_TIMEOUT)`, like every other tick step. Inside it, `settle_orphan` takes `operation.lock` and `drain_mutation`, whose `Worker::stop` waits until the native thread exits; unbounded, one stalled call held the Runtime gate and the operation lock for every later tick. A timeout maps to `Recovery { in_flight: true }`, which retries at the pace.
- `settle_orphan` now always calls `ReadSource::settle_one_shot` first, orphan or not. A tick dropped at its bound leaves its own getter job in flight with no orphan, and nothing else retires it on the tick path.
- The tick returns before the gate when the lifecycle reports low power (`admission_epoch` probe returns None) and records no `ticked`, so the first tick after a resume reconciles at once.
- A tick whose reconciliation clears the pause leaves `ticked` as None, matching the `publish_one_shot` reset; otherwise the next pause waited for an epoch move.
- The pace check comes before `recovery_owed`, so an unreadable record (which `laptop_control_pause` does not cache until a reconciliation publishes) is reread by the tick only at its pace. Managed also caches its load, failures included, and refreshes it at each reconciliation.
- A Stop aborts a running one-shot request with the Service and nothing settles its orphan: the entry stays pending for the next start, and an acknowledged microphone indicator restarts unconfirmed. Documented rather than settled inside `drain_by`.

## Tried and ruled out
- Asserting a paused thermal write (`rig.set`) while the tick's own getter is still held: the write's drain waits on the held worker and the test hangs. Release the frame first.

## Watch out
- `consoled` in readiness_tests/one_shot.rs now returns `(present, reads)`: the console-presence switch and the console read count.
- `Acknowledged if readable().is_none()` is the only evidence guard in `settle_orphan`; `a_dropped_acknowledged_readable_request_is_read_back` pins it.
