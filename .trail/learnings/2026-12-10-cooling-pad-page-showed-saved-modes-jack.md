---
title: Cooling pad page showed saved modes during retained recovery
author: Jack
date: 2026-12-10
branch: fix/cooling-pad-recovery-selectors
cost: { minutes: 14, tokens: 192232 }
touches:
  - docs/cooling-pad.md
  - src/OpenBlade.Tray.Core/CoolingPadViewModel.cs
  - tests/OpenBlade.Tray.Tests/CoolingPadViewModelTests.cs
---

## Decided
The pad page selects fan and lighting modes only while the service reports `Active`. Before this, `RecoveryRequired` (restoration state retained after a failed sleep handback, a lost connection under Notify me, an unplug, or a paused write) also showed the saved request as selected. That made the page claim e.g. Quiet Automatic and Off while the pad ran its own settings, and choosing the saved mode again sent nothing. The non-mode options still load from `Requested`, so the next choice sends the service's saved profile and source.

## Tried and ruled out
Resuming automatically from `RecoveryRequired`: `ResumeSavedControlAsync` deliberately resumes only after a clean handback; retained state waits for the user. Not changed.

## Watch out
Service logs live under C:\ProgramData\OpenBlade and need elevation; the Session Agent log only records the low-power relay status (Blocked/Applied), not which cleanup blocked. On this machine every suspend relay since Dec 8 reported Blocked, so it was not established whether the pad handback itself was the blocked part.
