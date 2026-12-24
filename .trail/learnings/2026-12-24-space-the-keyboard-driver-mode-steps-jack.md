---
title: Space the keyboard Driver-mode steps a silent device does not answer
author: Jack
date: 2026-12-24
branch: fix/native-thermal-read-backoff
touches:
  - ".github/workflows/rust.yml"
  - docs/windows-native-service-special-keys.md
  - docs/windows-rust-development-service.md
  - tools/openblade-windows-host/src/windows/scm/installed/driver_mode.rs
  - tools/openblade-windows-host/src/windows/scm/installed/driver_mode_owner.rs
  - tools/openblade-windows-host/src/windows/scm/installed/driver_mode_tests.rs
  - tools/openblade-windows-host/src/windows/scm/installed/fan_curve_loop.rs
  - tools/openblade-windows-host/src/windows/scm/installed/hyperboost_pad.rs
  - tools/openblade-windows-host/src/windows/scm/installed/mailbox_read.rs
  - tools/openblade-windows-host/src/windows/scm/installed/query_backoff.rs
---

## Decided
- The keyboard Driver-mode owner's step waits 15, 30, 60, 120, 240, then 300 s after a step the device did not answer (`step_spacing` with its own schedule, `driver_mode_owner::WAITS`). A confirmed mode from any read, an answered thermal read after an unanswered one, or a new read admission ends the wait. The 254 IDs last over 20 hours alone, 10 hours beside a client that polls, 57 minutes beside that client and an active curve.
- A wait only skips the job. The step's due times keep moving as before, so the first step after a wait runs at its usual 15 s time and no write comes earlier or twice.
- The early refresh (`REQUERY_LEAD`) runs for a confirmed mode only: nothing is published after an unconfirmed read that it could keep.

## Tried and ruled out
- Letting a failed refresh start the wait: one lost reply would then delay the acquire 5 s later, which today recovers the status.
- The loops' 1 to 15 s waits: the owner already runs every 15 s, so they would save nothing.
- A wait for automatic Fan Stop at the 1 s cool time: its entry needs an adapter class under 15 s old, so a device that stops answering costs at most about 15 IDs.

## Watch out
- The release to Normal at a suspend and at Stop never asks the spacing. Keep it that way.
- If only 00/84 goes unanswered while thermal reads are answered, a client's own read jobs still query 00/84 every 15 s, about 4 IDs a minute. The owner's wait does not cover them.
- `driver_mode_age_for_tests` ages the wait too; `driver_mode_due_for_tests` clears it.
