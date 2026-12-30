---
title: "Native writesBlocked says what managed's says; a missing fresh read is no block"
author: Jack
date: 2026-12-30
branch: fix/native-status-write-block
cost: { minutes: 420, tokens: 1200000 }
touches:
  - tools/openblade-windows-host/src/service_status/write_block.rs
  - tools/openblade-windows-host/src/service_status/client_view.rs
  - tools/openblade-windows-host/src/windows/scm/installed/mailbox_read.rs
  - tools/openblade-windows-host/src/windows/scm/installed/device_verification.rs
  - tools/openblade-windows-host/src/windows/scm/installed/thermal_mutation.rs
---

## Decided
- This supersedes the three 2026-12-11 notes "Native writesBlocked is one fold", "is assigned last from the status's own evidence" and "reads one write fence registered on the Reader" where they say that a status without a fresh read is blocked, that a retained or redacted status forces true, or that one-shot and Fan Stop blocks are added afterwards. The write fence probe on the `ReadSource` stays. It also ends `writes_held` of "Native cooling pad follows plugged in".
- Managed's flag has no freshness term and no expiry, so native's has none. `ReadSource::with_write_blocks` gathers `WriteBlocks` as the last step of `project_device`, after verification, and `Snapshot::blocks_writes` (`service_status/write_block.rs`) is the only rule. Redaction, an unreadable private family and the late client view change a fact and derive again. Nothing sets the flag by hand.
- New blocks native did not have: the third failed reading in a row, a classification round without a class while a reading or probe was in doubt (`classless`), and a step whose reading contradicts Windows power (`retain_contradicted_power`).
- An inactive session's view keeps the Service's own flag, as `ControlRequestHandler.ProjectStatus` does. An active caller of another account is blocked.

## Tried and ruled out
- Blocking an unnamed charger for any transient reason: `status-observation-vectors.json` ("a failed read outranks the unclassified adapter") shows managed open there. Only a classification that completes beside the reason blocks.
- Copying the last published flag into a late client view: the current blocks must show. The view derives again over the power facts it shows.

## Watch out
- Consumers that waited behind the permanent block now run between readings (mute lights, performance shortcut, uniform frame ladder, plugged-in profile on an unnamed charger). None may treat the flag as admission; `writes_blocked_guard_tests` lists the files that may name it.
- An unsettled journal row still outlasts managed's readback, and an unconfirmed lighting write names Lighting without blocking.
- A test rig needs `laptop_pending_read` to answer, and external presence, or every status of a one-shot build stays blocked.
