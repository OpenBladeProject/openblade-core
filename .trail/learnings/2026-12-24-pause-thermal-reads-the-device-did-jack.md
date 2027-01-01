---
title: Pause thermal reads the device did not answer (P75)
author: Jack
date: 2026-12-24
branch: fix/native-thermal-read-backoff
touches:
  - ".github/workflows/rust.yml"
  - docs/windows-native-service-special-keys.md
  - docs/windows-rust-development-service.md
  - tools/openblade-windows-host/src/discovery/hid_lease/performance.rs
  - tools/openblade-windows-host/src/discovery/hid_lease/performance/fan_rpm_tests.rs
  - tools/openblade-windows-host/src/discovery/hid_lease/performance/mcu_version_tests.rs
  - tools/openblade-windows-host/src/discovery/hid_lease/performance/mutation_fixture.rs
  - tools/openblade-windows-host/src/discovery/hid_lease/performance/thermal_reads.rs
  - tools/openblade-windows-host/src/discovery/hid_lease/performance/transaction_tests.rs
  - tools/openblade-windows-host/src/discovery/hid_lease/performance/windows.rs
---

## Decided
- Ordinary thermal reads pause after one that was sent and not answered (`thermal_pause`): 15 s doubling to 5 min, one pause for polls and the Service's own reads. The worker thread reports each read through `Queries.thermal_reads`, so a read whose caller already left still counts.
- A tray poll and "Check current state" are told apart on the wire: a poll never sends an empty live-reading mask, the check always does. Decide on the request's own fields, not the effective mask, which is 0 for every request in a build without live readings.

## Tried and ruled out
- Counting every failed observation: a pair that was answered but does not decode spends no ID, so only a request still held in `Reader::request` counts. `replied` therefore keeps the request until its terminal reply.
- Testing cancel and lost admission through the ReadSource rig: its worker runs on a paused clock, so a silent read can end before the test acts. Test them on the Reader (`transaction_tests`).

## Watch out
- The one-second fan curve loop repeats a step whose preread is not answered, and changes are never paused, so it can still use up IDs. Pausing it would also delay the fail-safe maximum.
- P62's collection discovery has its own pause; an explicit check or change must pass through that one too when the branches meet.
