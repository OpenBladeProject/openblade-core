---
title: One recovery rule for every reconciled driver worker exit
author: Jack
date: 2026-12-12
branch: fix/driver-worker-recovery-latches
cost: { minutes: 19, tokens: 224294 }
touches:
  - AGENTS.md
  - CHANGELOG.md
  - docs/snap-tap.md
  - src/OpenBlade.SessionAgent/SnapTapDriverLoop.cs
  - src/OpenBlade.SessionAgent/SnapTapDriverSupervisor.cs
  - tests/OpenBlade.SessionAgent.Tests/SnapTapDriverSupervisorTests.cs
  - Directory.Build.props
---

## Decided
PR #1075 (2026-12-12) supersedes the 2026-12-12 startup-stall learning's suggested fix. Instead of admitting started:false stalls into IsKilledStall, the per-cause predicates IsCleanStall, IsKilledStall and AdmitsFunctionRowContextPause are gone. After any worker exit whose hooks the guardian cleared and read back, the live supervisor rearms via AwaitRecovery: budget 5 per 10 min, backoff 1 s doubling to 16 s (at least 5 s after possible output), then an unbounded wait for an active console session and AllReleased, then ClearJournalLatch. The owner asked for this ("fix it and all other paths") after six distinct latch paths in five weeks; AGENTS.md rule 6 was widened to match. On a stop, DecideStop closes, reports or latches. Process.Start/job.Assign get 3 attempts, since the worker waits on the start gate before any work.

## Tried and ruled out
Widening one predicate per incident (#1035, #1072, context pause): each fix left the next cause latched. The SnapTap log had 15 ReconcileHooks/RecoveryRequired latches from 2026-10-29 to 2026-12-12, every one with verified reconciliation.

## Watch out
The post-reconcile path in Run is still only covered through DecideStop and AwaitRecovery, not end to end. Still latched by design: changed hook ownership, unconfirmed cleanup, a worker that does not exit, budget exhaustion after an uncertain exit, and a stop with a key down. A clean exit that exhausts the budget ends as Failed or Unavailable with Recovery=BudgetExhausted, and the coordinator still needs a preference toggle then.
