---
title: The second try of a roll proves which segment it accepts
author: Jack
date: 2026-12-30
branch: fix/native-journal-roll-retry
touches:
  - docs/windows-rust-thermal-history.md
  - tools/openblade-windows-host/src/windows/scm/installed/mailbox_read.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/reserve_again.rs
  - tools/openblade-windows-host/src/windows/scm/installed/thermal_history_store.rs
  - tools/openblade-windows-host/src/windows/scm/installed/thermal_history_store_tests.rs
---

## Decided
- The second try of a roll takes a journal without rows as the new one only if its last sealed segment holds exactly the rows the request had. An empty tail alone also fits an older or removed journal.
- `GuardedReadCustody::journal_reserve` asks `verify_reservation`: an owner record that another program has open is returned with its sharing violation and neither latched nor revoked. The second try uses `verify_integrity`, so a record that is still held ends the custody as before.
- Once `rename_over` succeeded, the roll has no deadline any more (`History.until` is cleared).

## Tried and ruled out
- Carrying the sharing violation through the guard without anything else: the lease is revoked and the guard latched by then, so the second try is refused anyway.

## Watch out
- This corrects the earlier note "A failed journal reservation is tried once more": before it, a held owner record never reached the retry when the guard met it. Every other guarded call still ends the custody on a held record.
- "No second try after a suspend" holds only while the suspend is in progress. After a resume it runs, and the request then writes Prepared and KnownNotSubmitted and sends no setter.
- Store tests that go through `Storage` give their requests 60 s: a debug build on a loaded host outlasts the real 6 s.
