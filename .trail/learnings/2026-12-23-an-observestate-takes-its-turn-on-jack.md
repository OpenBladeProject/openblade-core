---
title: An ObserveState takes its turn on the read lane
author: Jack
date: 2026-12-23
branch: fix/native-first-observation-flake
touches:
  - tools/openblade-windows-host/src/windows/scm/installed/mailbox_read.rs
---

## Decided
An ObserveState waits for whichever job holds the read lane, bounded by its request's deadline, and is admitted again after the wait. The Service's own reads still never queue. This replaces the refusal of 2026-11-12 for client requests only: the Service reads the device as it starts and after each lifecycle notice, so a client could be refused with nothing wrong.

## Tried and ruled out
Waiting only for the Service's own reads, as the Fan Stop maintenance read was waited for. The keyboard Driver-mode step and a paused-record reconciliation hold the same lane at the same start tick. Waiting for the first read in the test alone would have hidden the refusal a real client gets.

## Watch out
A test that polls one ObserveState and awaits a second before it releases the first now waits forever. Create the second outside `scope_observe_state`, or join the two.
