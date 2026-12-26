---
title: Defer keyboard driver rearm during screen-off standby
author: Jack
date: 2026-12-26
branch: fix/standby-keyboard-rearm
touches:
  - src/OpenBlade.SessionAgent/SnapTapDriverLoop.cs
  - src/OpenBlade.SessionAgent/SnapTapDriverSupervisor.cs
  - src/OpenBlade.SessionAgent/WindowsSessionDisplayStateSource.cs
---

## Decided
For #1116, defer launches of the shared Razer keyboard worker while Windows reports the session display off. Automatic resume alone is not proof of interactive wake. Check again at hook setup and submission, not on the active input path. Distinguish a worker still awaiting its first display notification from a confirmed dark display, or its supervisor can launch it repeatedly.
## Tried and ruled out
An input-method retry cannot fix a latched journal when fresh enumeration still sees a hook. The worker had reached OwnershipRecord after readback. HooksSet counts completed durable records, not actual installed hooks. Give only admission and durable recording the bounded extended heartbeat window, never driver requests.
## Watch out
Use the bounded late-exit wait before deciding recovery failed, not in finally after abandoning reconciliation. Keep exact worker exit, evidenced cleanup, release and budget checks. The simulated standby case covers all admitted hook sets, not an attended hardware wake.
