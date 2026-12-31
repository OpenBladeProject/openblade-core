---
title: A worker that never returns counts as failed readings
author: Jack
date: 2026-12-31
branch: fix/native-status-write-block
touches:
  - tools/openblade-windows-host/src/windows/scm/installed/device_verification.rs
  - tools/openblade-windows-host/src/windows/scm/installed/mailbox_read.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/write_doubts.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/gpu_clock_tuning.rs
  - docs/windows-native-thermal-mutation.md
---

## Decided
- An observation that its own deadline ends while it waits for a worker that does not stop counts as a failed reading (`Cadence::draining`), so the third one blocks as for a silent laptop. It counts only after a wait of 0.5 s, at its deadline and under the admission it began with. The stop keeps no bound and nothing is sealed: the thread may still come back, and one reading that succeeds ends the block.
- Only a driver read that settles it ends the block of a GPU clock submission in doubt. A power change allows one more read that ignores the GPU's activity; if that read fails, the block stays until the GPU is active or the power changes again. Managed drops its pending confirmations at a classified power change instead. This corrects "until ... the power changes" in the learning "A write is running only while somebody waits for it".

## Tried and ruled out
- A bound on the worker's stop, or a seal after a while: a stuck transfer can still end, and a sealed laptop needs a restart.
- Counting every observation that is cut there: a caller that leaves, or one with little time left, says nothing about the worker.

## Watch out
- The observation's GPU read must stay out of low power (`publish_gpu_clock_lane`). No test failed without that condition until `an_observation_in_low_power_reads_no_gpu_for_a_submission_in_doubt`.
