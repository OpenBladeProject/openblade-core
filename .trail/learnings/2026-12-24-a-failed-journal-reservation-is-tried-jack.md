---
title: A failed journal reservation is tried once more
author: Jack
date: 2026-12-24
branch: fix/native-journal-roll-retry
---

## Decided
- When `files.reserve` fails, `Storage::reserve_rows` reads the journal once more for the same request, through one function for preset, fan and battery rows. That read finishes this process's own roll (`Store::journal_reserve_again`). Only when it fails too does `Storage` quarantine itself, with the first error.
- The second try has at most 500 ms and never passes the request's deadline, because a Stop that arrives meanwhile waits for it out of its 2 s drain. It is skipped when the last authentication took longer than what is left (about 35 sealed segments at 14 ms each).
- It needs a fresh authorization, finishes only a roll that this process began, and only of the rows the request saw.

## Tried and ruled out
- Keeping the authenticated head after a failed roll, to spare the second authentication: every error drops the head on purpose, and that rule is easier to trust than an exception to it.

## Watch out
- `Pace` times the first row, and a full journal needs the second authentication before it. A request may still end as too slow before its first setter; nothing is quarantined and the next one works.
- `Files::reserve_again` and `ReadCustody::journal_reserve_again` refuse by default. A new layer between `Storage` and the store has to pass them on, or the second try is silently gone.
- An owner record that another program holds arrives as a fatal admission over a sharing violation. Ask `held_elsewhere`, not `is_fatal_admission` alone, before calling a custody lost.
