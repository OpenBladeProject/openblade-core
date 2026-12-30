---
title: "Native unclean ends: what Retired means and how Setup proves an exit"
author: Jack
date: 2026-12-22
branch: fix/native-unclean-end-recovery
---

## Decided
Retired means a run is over and left nothing in doubt. A Stop reads only the journal's active tail (`Store::retire_active`, owner_retirement.rs) and leaves the run Active, without a drain, when the last row is unsettled, a fan claim is open, a stage or half a roll is there, or the tail cannot be read. Setup then classifies that end as it classifies a crash. Setup takes every undrained launch as exited once it holds the generation's `attempts\custody.lock` (`WindowsNativeAttemptHistory.RequireEnded`), and writes its `exited-` record after all refusal checks. A run that was only Reserved never started, so another run may follow it and it can be sealed. Owner, launch, drain and read-run records are published through a stage and a rename. Both languages judge tests/data/native-unclean-ends-v1.json.

## Tried and ruled out
- Authenticating the whole journal at Stop: about 15 ms for each MiB, and the Stop budget is fixed. A roll closes only settled rows without an owned fan, so the tail decides.
- A process ID, a creation time or the service state as proof of an exit: only custody held by Setup proves it.
- Accepting Retired over an unsettled row in Setup: nobody would own the doubt, so it stays refused.

## Watch out
- `Reserved` and `drained` is a clean end; `Active` or `Retiring` with a drain is refused.
- When the publication of Active, Retiring or Retired fails, the record may be in place (`phase_unknown`), so the process neither retires nor drains.
- Setup still refuses an interrupted journal roll and a Driver-mode doubt, even after a proven exit.
- After Setup hands a crash back, the owner chain stays Active, so every later native generation is recovery-only.
