---
title: "A look closes an interrupted performance, HyperBoost or battery row by reading"
author: Jack
date: 2026-12-30
branch: feat/native-same-process-reconcile
---

## Decided
Row 90 (Reconciled) serves fan, performance, HyperBoost and battery limit rows without a new member; `Entry::stage` and the C# `Reconciles` derive the stage from the reading, so the two readers and `thermal-reconcile-v1.json` change in one commit. Only the process that wrote the row looks at it. A third value keeps the row open.

## Tried and ruled out
Temporary full charge: an enable read as On would need an owner for its automatic cancel, so `looked_at` leaves it out. Reporting a look's unanswered read to `thermal_pause`: an open row would keep the pause alive, so the look has its own `step_spacing`.

## Watch out
A new row width changes every exact journal reservation: use `Entry::widest_row`. A held-clock test that holds the port's mutex guard across a second lock in one `let` hangs instead of failing.
