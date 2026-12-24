---
title: A Stop retries held records and never one in doubt
author: Jack
date: 2026-12-23
branch: fix/native-unclean-end-recovery
---

## Decided
- A failed publication says whether the record may be in place (`Unpublished::in_doubt` in `sealed_files.rs`). A failure that certainly changed nothing (held, or the time was over before the rename) is tried again while the Stop has time. One in doubt is never published again: the Stop reads the history again and goes on only when it ends in exactly that record.
- All records of a Stop share one end (`Origin::records_end`, `drain_plan::STOP_RECORDS`), set where the drain begins. It lives on `Origin` so that three shared traits kept their signatures.
- Setup's `CanNoLongerStart` counts on the native launcher refusing any `attempts\exited-*`. Both sides now have a test for it.

## Tried and ruled out
- A time budget for each record: two held stages alone then outlast the Stop's window, and Windows ends the process before its drain.

## Watch out
- A mutant that gives one step its own time survives a test with an end that is already over. It needs a holder that stays longer than one record's time, or an earlier step that uses up the time.
