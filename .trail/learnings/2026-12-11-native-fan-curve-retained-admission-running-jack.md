---
title: "Native fan curve: retained admission, running-curve matching, battery gap"
author: Jack
date: 2026-12-11
branch: feat/native-fan-curve
touches:
  - docs/windows-rust-native-fans.md
---

## Decided
- The native curve loop judges confirmed manual fans and HyperBoost from the reader's retained thermal observation (ReadSource::confirmed_manual_fans, confirmed_hyper_boost), never from the publication: decorate_at drops confirmed_state 5 s after the last read while a client subscribes, and the loop requests no read.
- A reconciliation of saved ManualCurve over manual fans whose live curve owner wrote the same settings at the same class is matching (FanPermit::curve_running sets unchanged), as managed FanModeMatches; otherwise it re-enters at 5400.
## Tried and ruled out
- A battery hand-back for curve fans: the 0581 vendor battery path writes Balanced DC 06/00, which FanPair::state does not admit, and Plan::select admits external sources only. Escalated; not guessed.
## Watch out
- Tests that expire the reading (expire_for_tests) no longer stop the loop; use a reading of Automatic fans to exercise the confirmed-manual gate.
