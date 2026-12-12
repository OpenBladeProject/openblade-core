---
title: Dead media keys from a lost final worker status after a heartbeat stall
author: Jack
date: 2026-12-11
branch: claude/serene-austin-71eb30
cost: { minutes: 5, tokens: 210025 }
---

## Decided
Dead media keys on RZ09-0581 from 2026-12-10T10:54:26Z (installed d589171a) were a lost final worker status, not a key-handling fault. The driver worker missed its 1.5 s input heartbeat after 75 min idle, honoured the stop and exited 0. Its final Off status (pid 17204, updatedAt 10:54:19.58Z) was left as an orphaned %LOCALAPPDATA%\OpenBlade\.snap-tap-<guid>.tmp: the WriteThrough flush and File.Replace were still blocked when SnapTapStatusPublisher.Dispose gave up after 2 s, and the exit code had already been chosen before Dispose (`return publisher.Failed ? 1 : 0` runs before `using var publisher` disposes). The supervisor read the stale earlier status, so IsCleanStall (exit 0 + Off) failed, IsKilledStall admits only exit -1 or 8, and the clean-exit branch with an observed HeartbeatTimeout published terminal Failed (state 5, ProcessExitCode=0) and returned. Nothing restarts the supervisor after that until a preference toggle or reboot.
The 2026-11-22 latch (Failed with exit 0) and the 2026-12-09 23:21Z lost Paused status (already absorbed by IsKilledStall's exit-8 branch) are the same mechanism: the same system stall that trips the heartbeat also delays the status write, and recovery is decided from that best-effort file.

## Tried and ruled out
No System events at 02:50-02:56 local apart from a BITS start-type change; no sleep. Not a focus or desktop issue: every heartbeat timeout in OpenBlade.SnapTap.log follows a long idle InputLoop (6-75 min) and nearly all rearm.

## Watch out
Fast triage: an orphaned .snap-tap-*.tmp whose processId is the worker, with a mtime at the latch second, proves the status was lost. Suggested fix: let exit 0 with no matching status from this worker take IsKilledStall's checks (verified reconciliation, released input, shared budget); a Failed status that did land must still latch. Structural option: make the worker's exit code self-describing so the file is diagnostics only.
