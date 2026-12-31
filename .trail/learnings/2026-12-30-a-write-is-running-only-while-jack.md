---
title: A write is running only while somebody waits for it
author: Jack
date: 2026-12-30
branch: fix/native-status-write-block
touches:
  - docs/windows-native-thermal-mutation.md
  - tools/openblade-windows-host/src/windows/scm/installed/device_verification.rs
  - tools/openblade-windows-host/src/windows/scm/installed/mailbox_read.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/write_doubts.rs
  - tools/openblade-windows-host/src/windows/scm/installed/thermal_gpu.rs
  - tools/openblade-windows-host/src/windows/scm/installed/write_doubt.rs
---

## Decided
- The row of a write is hidden from `unconfirmedWrites` and `writesBlocked` only while the future that started the job still waits for it (`AwaitedJob`). A dropped request or step leaves its row named and blocking at once, also while the setter is still in the driver.
- A write or read worker that never confirms its stop is `controlsOffReason` 6: nothing reads or writes the laptop again in that process.
- A GPU clock submission in doubt blocks, because each observation makes the read-only driver read that can end it (`settle_gpu_doubt`). `write_doubt.rs` decides for each doubt without a row whether it blocks; lighting is the one that does not.
- A write job whose own reading the laptop left unanswered counts as a failed reading, once per job, when the job is retired. An unanswered setter does not: it leaves its row in doubt, and managed gives no transient reason for it.

## Tried and ruled out
- The mutation phase as the sign of a running write: only a later caller leaves it, so after a request was cut at its deadline the row stayed hidden until something observed.
- Blocking on a GPU doubt without the observation's own read: only the next thermal request ended it, and a blocked Tray cannot send one.

## Watch out
- An idle dGPU is not woken for that read, as in managed. The block then lasts until the GPU is active, the power changes or the Service restarts.
- A request cut after the first setter of a pair leaves a laptop whose zones differ, and such a pair gives no reading. Tests that observe afterwards hold the second setter.
- A held setter in the fixture keeps the real clock for later jobs until `held_write` is cleared.
