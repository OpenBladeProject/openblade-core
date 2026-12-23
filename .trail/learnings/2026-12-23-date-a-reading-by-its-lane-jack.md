---
title: Date a reading by its lane job
author: Jack
date: 2026-12-23
branch: fix/native-first-observation-flake
touches:
  - tools/openblade-windows-host/src/windows/scm/installed/mailbox_read.rs
---

## Decided
Each reading carries when its job held the read lane (`ReadConfirmation::taken`), and only that orders readings. A write used to be dated when its request stored it. An ObserveState queued behind a paired preset and GPU clock write then read after the write and was discarded as older. A write whose reading is superseded publishes its saved intent and leaves the later reading published and retained (`ReadSource::rebase_mutation`).

## Watch out
A writer takes the date right after `ReadSource::mutate` returns, before anything else it awaits. A later step of the same request does not renew it.
