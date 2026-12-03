---
title: Dead media keys after a stalled stop whose context stop failed
author: Jack
date: 2026-12-02
branch: fix/driver-function-row-stall-stop
cost: { minutes: 16, tokens: 223444 }
touches:
  - CHANGELOG.md
  - Directory.Build.props
  - docs/snap-tap.md
  - src/OpenBlade.SessionAgent/FunctionRowDriverContext.cs
  - src/OpenBlade.SessionAgent/SnapTapDriverLoop.cs
  - src/OpenBlade.SessionAgent/SnapTapDriverSupervisor.cs
  - tests/OpenBlade.SessionAgent.Tests/SnapTapDriverSupervisorTests.cs
---

## Decided
Media keys dead on RZ09-0581 at 2026-12-02 06:35 local (build d1cf84d4) were a fourth latch path. Twice, about 25 s after an IntelTraceAgentService "system power changed" event, the driver keyboard worker missed its 1.5 s input heartbeat. The first stop exited cleanly and rearmed. The second exited 1 with Worker/Run/Cleanup/CleanupFailed and no context, after 3 s in Cleanup. The supervisor reconciled to Hooks=[] but latched, because IsKilledStall refuses a worker that published its own failure. With no terminal failure and no named context, the only candidate is FunctionRowDriverContext.Stop() returning false. Its five 1 s WaitAsync steps shared one try block, so a slow observer also skipped the pump's native-brightness reset. PR #1035 runs each step independently (FunctionRowDriverStopOutcome: TimedOut vs Faulted, and only a fault or any Pump failure makes output uncertain). The worker names the failed stop step, and the supervisor admits exit 9 after an input-loop heartbeat timeout (AdmitsFunctionRowContextPause).

## Tried and ruled out
Kernel-Power events: there were none, so the laptop did not sleep. The OpenBlade service log under ProgramData is access-denied from the user shell. A drain timeout is unlikely, because the 3 s were spent inside the Cleanup stage, which starts after the drain.

## Watch out
The lost exception was never recovered, so "timeout" is the most likely cause, not a proven one. On the next occurrence, the worker status Context says Condition=StopFailed; Step=...; Outcome=TimedOut|Faulted. Triage: function-row-status-1.json, keyboard-driver-owned-<pid>.json, and the "SnapTap worker heartbeat timeout" lines in OpenBlade.SnapTap.log.
