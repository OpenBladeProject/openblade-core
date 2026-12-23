---
title: "Native thermal history: keep the sealed head and its files"
author: Jack
date: 2026-12-22
branch: perf/native-thermal-history-reads
touches:
  - tools/openblade-windows-host/src/windows/scm/installed/thermal_history_store.rs
  - tools/openblade-windows-host/src/windows/scm/installed/durable_owner.rs
  - rust/crates/openblade-domain/src/thermal_history.rs
  - tools/openblade-windows-host/src/discovery/hid_lease/performance/mutation.rs
---

## Decided

- A native process authenticates the sealed thermal segments once, at its first journal read under the owner writer lock, and keeps `Sealed` (sequence, head digest, last sealed row) with every sealed file open without sharing (`Kept` in `thermal_history_store.rs`). A row checks only the active tail against it.
- The held handles are what makes the kept head safe: Windows refuses any other data open, rename or deletion. The per-row list of names finds an added file. Every operation takes the head out first and puts it back only on success.
- An owned cleanup charges its rows at the journal's last measured append (`Storage::last_append`), not at a device exchange.

## Tried and ruled out

- A cheap per-row check of names, sizes and times instead of handles: it proves nothing about the bytes, because times can be set.
- Folding segments: a start costs about 14 ms of CPU for each 1 MiB segment, so it is not needed until roughly 70 segments, unless a timer-driven writer such as fan curves is packaged.

## Watch out

- A test that reads, rewrites or deletes a sealed file must drop the Store first, as Setup only reads after the process released the writer lock.
- `Store::kept` is declared before `lock` so the handles close before the lock does. Keep that order.
- Pacing tests that relied on rows being charged at an exchange need slower exchanges now.
