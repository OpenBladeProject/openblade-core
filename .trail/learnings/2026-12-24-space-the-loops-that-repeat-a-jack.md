---
title: Space the loops that repeat a write a silent device does not answer
author: Jack
date: 2026-12-24
branch: fix/native-thermal-read-backoff
touches:
  - docs/windows-native-model-contracts.md
  - docs/windows-native-thermal-mutation.md
  - docs/windows-rust-development-service.md
  - docs/windows-rust-native-fans.md
  - tools/openblade-windows-host/src/discovery/hid_lease/performance/fan.rs
  - tools/openblade-windows-host/src/discovery/hid_lease/performance/mutation.rs
  - tools/openblade-windows-host/src/discovery/hid_lease/performance/mutation_fixture.rs
  - tools/openblade-windows-host/src/discovery/hid_lease/performance/thermal_reads.rs
  - tools/openblade-windows-host/src/discovery/hid_lease/performance/transaction_tests.rs
  - tools/openblade-windows-host/src/discovery/hid_lease/performance/worker_tests.rs
---

## Decided
- The two loops that would repeat a write every second or two on a device that answers nothing, the fan curve's step and HyperBoost's exit after the pad left, space their tries 1, 2, 4, 8, then 15 s (`step_spacing`). With an active curve the 254 IDs last 62 minutes. An answered read, a new read admission or an applied step ends the wait.
- A mutation job counts itself when it ends with a request unanswered, so an unanswered 07/8C after an answered 0D/82 is spaced too. The thermal pause alone does not see it.
- Explicit checks and mutation jobs pass P62's discovery pause through `Queries::at_once`.

## Tried and ruled out
- Using the 15 s to 5 min thermal pause for the curve: the fail-safe maximum would come up to 5 minutes late once the device answers.
- Copying managed: it retries once after 5 s, then drops fan ownership, so its curve and fail-safe stay stopped until the fans are applied again.

## Watch out
- `Attempt::read_channels` does not report to the pause; only `read_reserved` does. A new caller reports its own unanswered read, as `fan.rs`'s rereads do.
- On a silent device the keyboard Driver-mode owner sends its 00/84 twice per 15 s and is not spaced: 254 IDs last about 32 minutes, about 21 beside a curve.
- A rig's application lease ends 15 s after its report, and the expiry reconciles in the same tick: count tries of one loop, not all 0D/82 requests.
