---
title: A holder delays a native activation and never ends it
author: Jack
date: 2026-12-24
branch: fix/native-activation-held
touches:
  - tools/openblade-windows-host/src/windows/scm/installed/owner_custody.rs
  - tools/openblade-windows-host/src/windows/scm/installed/durable_owner.rs
  - tools/openblade-windows-host/src/windows/scm/installed/mailbox_read.rs
  - tools/openblade-windows-host/src/sealed_files.rs
  - tools/openblade-windows-host/src/held_file.rs
---

## Decided
- An activation has three steps (Reserved, Active, the open handle on the Active record) and `Store::activate_bound` goes on from the one it reached. `Unpublished::in_doubt` alone decides whether the process is fenced (`ActivationFailure::Uncertain`, reason 9). A held stage is only a refused change.
- The read thread never sleeps for a holder: the store tries both stages once (`Folder::publish_once`) and `ReadSource::activate` sleeps between tries for at most a second, with a fresh admission before each. The phase is ReaderDrain while it sleeps, so a dropped request leaves nothing behind.
- The record that ends the owner history stays open in the process (`owner_custody.rs`), shared for reading. It used to be reopened without sharing before every authorization, so any reader could end the Service.
- What a start opens before it records its read run is opened again for `START_TIME` (`held_file::while_held`), because a failure there lasts for the life of the process.

## Tried and ruled out
- Making a held owner record a non-fatal custody error. About 25 callers of `verify_integrity` turn any error into the end of the Service, so not failing is much simpler than failing softly.
- Waiting inside the store with `publish_record`: up to six seconds on the read thread, half of the budget of the request gone.

## Watch out
- Nothing outside the process can rename, delete or rewrite the last owner record while a Store lives. Tests that change it have to release it first (`last_file.release`).
- A step that may have published something must not go through `while_held`, whatever error it returned.
- rustfmt runs for minutes in the build queue and rewrites files edited meanwhile. Check that edits made during it are still there.
