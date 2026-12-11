---
title: "Native fan curve: exact ownership rule and stale targets"
author: Jack
date: 2026-12-11
branch: feat/native-fan-curve
touches:
  - tools/openblade-windows-host/src/windows/scm/installed/fan_mutation.rs
  - tools/openblade-windows-host/src/windows/scm/installed/fan_curve_loop.rs
  - tools/openblade-windows-host/src/windows/scm/installed/thermal_drift.rs
  - docs/windows-rust-native-fans.md
---

Supersedes 2026-12-11-native-fan-curve-retained-admission-running-jack.md on the running-curve rule: the class is NOT compared, and that note's "at the same class" is wrong.

## Decided
- One shared rule, exactly_owned_curve (fan_mutation.rs), mirrors managed IsExactFanIntentOwned for a running ManualCurve. The owner must hold a curve (owned, not released, outstanding, a v4 curve record with targets), and the drift tracker must own the manual fans (Tracker::owns_manual_fans). The loop's admission (Runtime::owned_curve) and a reconciliation's match (FanPermit::curve_running) both use it.
- A reconciliation matches a running curve, writing no fan setter, only when four things hold:
  - its reading shows manual fans;
  - the owner is the same user and session and wrote the same saved curve;
  - the tracker owned the fans BEFORE this reconciliation's reading was judged (Transition::owned_manual_fans, captured in Transition::decide).
  The class is not compared.
- The loop trusts the record's targets only after a step it applied. Loop::stale starts true, every reset sets it, and an applied step clears it. A run after start or after a non-admission writes even targets equal to the record's, including the fail-safe maximum, as managed ClearLastFanCurveTargets does.
## Tried and ruled out
- Asking the tracker at match time: Tracker::decide re-owns fans that show the saved mode before its Overwrite return. That clears the external-change latch, so the running curve adopts fans changed outside OpenBlade (review D-1).
## Watch out
- The loop's first admitted run after an entry rewrites 5400 once. Tests that expect a skip must step once first.
- On the AC return from battery, the power-source reconciliation matches the running curve and writes nothing. The loop, reset while not admitted, steps.
- Low-power cleanup leaves owned manual fans alone. Only owned Stop attempts a hand-back.
