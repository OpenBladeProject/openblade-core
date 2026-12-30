---
title: "Count only reads the laptop was sent towards the write block"
author: Jack
date: 2026-12-30
branch: fix/native-status-write-block
---

## Decided
- A read that a pause skips sent nothing, so it is neither the third failed reading that blocks writes nor an answer that opens them. `thermal_pause` decides that in `observe_at`; for a laptop without a reviewed usage pair the worker's job says so (`ReviewedQuery::waited`).
- `Cadence::found_no_class(stood)` counts only a reason that stood before the round's own reading. That reading is a whole thermal read, so its failure publishes `RefreshingControls` itself, and one missed reply in an adapter round used to block an unnamed charger. Managed's samples are no observation.
- The third failure comes about 15 s later than managed's on a silent laptop. It is display time only, since each write takes its own prereads.

## Tried and ruled out
- Counting a skipped poll as a failed one to match managed's second 4: two missed replies would then block for the whole pause.
- Advancing the test's Tokio clock to pass a pause: the worker thread has its own clock and writes the pause's end with it, so a clock moved on in the test ends the pause at once. Age the pause instead (`age_thermal_pause_for_tests`).

## Watch out
- No adapter round is taken while the thermal reads pause, so a contradicted class or `classless` keeps blocking until the pause ends or an explicit check answers.
- After a long silence a laptop that answers again stays blocked for up to 5 minutes unless someone checks the current state.
