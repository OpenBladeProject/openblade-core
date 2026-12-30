---
title: "Read again soon after a notice, and pause only after two missed replies"
author: Jack
date: 2026-12-30
branch: fix/native-thermal-read-backoff
touches:
  - docs/windows-native-lighting.md
  - tools/openblade-windows-host/src/windows/scm/installed/driver_mode_owner.rs
  - tools/openblade-windows-host/src/windows/scm/installed/lighting_mutation.rs
  - tools/openblade-windows-host/src/windows/scm/installed/lighting_restore.rs
  - tools/openblade-windows-host/src/windows/scm/installed/mailbox_read.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/lighting_restore.rs
  - tools/openblade-windows-host/src/windows/scm/installed/step_spacing.rs
  - tools/openblade-windows-host/src/windows/scm/installed/thermal_mutation.rs
  - tools/openblade-windows-host/src/windows/scm/installed/thermal_pause.rs
  - tools/openblade-windows-host/src/windows/scm/installed/thermal_pause_tests.rs
---

## Decided
- After a session, power or suspend notice the first unanswered thermal read waits 15 s, not the grown pause, and the next goes on where the pause was: at most one more ID a notice. `step_spacing` does the same with its first wait.
- The pause starts at the second unanswered read in a row. One missed reply no longer disables the tray for 10 to 15 s, because the poll 2 s later reads again. The 254 IDs still last over 20 hours, the 31 of 34 models 1 hour and 52 minutes.
- Production and the test fixture run one mutation job through `Reader::mutation_job`, which sets the reporting, so the loop tests exercise that line.
- The lighting restore pass spaces its 07/8C as the Driver-mode owner does (`step_spacing::PERIODIC`, 15 s to 5 minutes).

## Tried and ruled out
- Restarting the pause's count at a notice: a laptop that stays silent and gets many notices would start over each time.
- Changing `query_backoff` itself: the 0D/88 and 07/8C observation queries share it, and one failure there disables nothing.

## Watch out
- The pause compares the admission a read ended under (`lease.authorize()` as the worker reports it), not the one it was queued under, so a notice that comes in between counts once.
- A fixture job may run on its own paused clock, ahead of the test's. Compare a pause's end with a margin.
- The cooling pad tests live under `cleanup::pad`. The filters `hyperboost_cleanup::pad` and `hyperboost_pad` match nothing and still pass.
