---
title: Cooling pad start reads the pad itself after an uncertain write
author: Jack
date: 2027-01-01
branch: fix/cooling-pad-reconnect-read
cost: { minutes: 3, tokens: 197440 }
touches:
  - CHANGELOG.md
  - Directory.Build.props
  - docs/cooling-pad.md
  - src/OpenBlade.Service/CoolingPadControlRuntime.cs
  - tests/OpenBlade.Service.Tests/CoolingPadControlRuntimeTests.cs
---

## Decided
Unplugging the pad can interrupt a curve, fan or keyboard-sync write, which sets WritesPaused. Only the Cooling pad page's automatic read cleared it, so the pending start waited until the page was opened. FollowSavedControlAsync now calls ReadAsync itself when writes are paused and a start is pending (reconnect, service start, sign-in, wake), then does an ordinary fresh apply. A failed read keeps writes paused and backs off from 5 s up to 5 minutes. A user's read clears that back-off. At most three automatic starts in ten minutes may have an uncertain write within 30 s (their own or the first updates after them), so a pad that drops off at every write is not written at each reconnection. After a failure, discovery polls every 250 ms for 2 s, because the normal 2 s poll misses a quick replug. This replaces the earlier choice to leave that read to the user or the page.

## Tried and ruled out
Reading automatically without a pending start: an uncertain write on a pad that stays connected still waits for the user, so a pad that stays connected is written again only after a new start (wake, sign-in or service restart). Counting every automatic read against the limit instead: ordinary repeated replugging would use it up.

## Watch out
Release control removes the resume record, so nothing reads or applies after it. The evidence for the pause in the field is the Application event log message "Read the cooling pad before restoring retained settings." Tested with simulated pads only; no physical reconnect was done.
