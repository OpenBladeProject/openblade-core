---
title: "Native cleanup pacing: shortest of the last four rows"
author: Jack
date: 2026-12-23
branch: perf/native-thermal-history-reads
touches:
  - tools/openblade-windows-host/src/windows/scm/installed/thermal_storage.rs
  - tools/openblade-windows-host/src/discovery/hid_lease/performance/mutation.rs
  - tools/openblade-windows-host/src/windows/scm/installed/durable_owner.rs
---

## Decided

- An owned cleanup charges its rows at the shortest of the last four rows the store journaled (`Storage::append_pace`, `AppendTimes`). This replaces the last row alone, which the learning about the kept sealed head describes: one stalled last row, however old, refused a fan handback at Stop that fits, and the fans stayed manual.
- A journal that is slow throughout has four slow rows, so the cleanup still does not start there.

## Tried and ruled out

- The last row, the median of three or five, the shorter of two, and the longest plus five times the second longest: replayed over 4,800 measured rows, each refuses more handbacks that fit, and none starts fewer that do not when the Stop comes long after the last row.
- Knowing a journal whose rows vary around the limit: no rule over past rows does. The shortest starts more of those that overrun than the last row does. An overrun has usually sent the Automatic setters, a refusal leaves the fans manual, so charging less is the better error.

## Watch out

- The rows on disk are checked only as the head of the new ones, so `journal_replace` itself must refuse a tail that does not end with a newline.
- A name added to `thermal-history` while a row is staged is found by the next row, one setter later.
