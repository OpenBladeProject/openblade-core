---
title: Capture tests that block a call need their own thread
author: Jack
date: 2026-12-23
branch: test/capture-dispose-timing
touches:
  - tests/OpenBlade.Capture.Tests/CpuPmOwnedDriverLifecycleTests.cs
  - tests/OpenBlade.Capture.Tests/CpuPmSupervisorCompositionTests.cs
  - tests/OpenBlade.Capture.Tests/So6120DirectDutySessionTests.cs
  - tests/OpenBlade.Capture.Tests/So6120InpOutBytePortTests.cs
  - tests/OpenBlade.Capture.Tests/BlockingCall.cs
---

## Decided
Capture tests that hold a call open now start it with BlockingCall.Start, which gives it its own thread, and wait up to 30 seconds. AdapterDisposeWaitsForEnteredCallAndPreventsLaterCalls failed on main (CI run 51276305708) while the same tree passed in its pull request: Task.Run did not start the call within 5 seconds, so the test failed before reaching the disposal it checks. Six tests in four files had the pattern.

## Tried and ruled out
Only raising the timeout. The test would still depend on the shared pool having a free thread.
Reproducing with 400 sleeping pool tasks. The pool grew fast enough for the old tests to pass. Capping it with SetMaxThreads at the processor count and queueing twice that many 8 second sleeps made four of the six old tests fail reliably enough to compare.

## Watch out
Why the runner was short of threads in that run is not known; the log only shows the late start.
