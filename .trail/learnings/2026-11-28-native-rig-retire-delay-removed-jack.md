---
title: "Native rigs: slow worker retirement is Service-clock only; one waiter per port"
author: Jack
date: 2026-11-28
branch: fix/native-rig-paused-clocks
---

## Decided
- device_mode_retire_delay (real-time sleep) is removed: no rig set it after the owner and record rigs moved to device_mode_retire_after. This corrects the 2026-11-28 note that said it stays for real-time rigs. device_mode_real_clock remains for the delay_at record rig.
- Fixture::retire_after allows one waiter per port and asserts it, because clock_until is a single slot the held clock paces to.
- A job-clock bound says nothing of the Service's own work after the job. a_stalled_release_job_ends_at_its_own_budget also bounds the whole release in real wall time (share minus the job budget); a 300 ms sleep after mutate_cleanup_in, which the job-clock check could not see, fails it.
- HANG_GUARD is one constant (discovery::performance::worker_tests) for the fixture, the readiness rigs and the mailbox tests.

## Tried and ruled out
- parked() on hooks_running() > 0: device_mode_on_query hooks every 00/84 query, so an earlier query's hook counted. The held query's hook now sets a flag the rig waits on.

## Watch out
- Entry-bound rigs on the skipping clock read the bound exactly (150 ms plus the 5 ms polls), so a bound that grows fails them.
