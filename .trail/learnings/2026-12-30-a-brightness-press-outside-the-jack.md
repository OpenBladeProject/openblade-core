---
title: A brightness press outside the mailbox lane
author: Jack
date: 2026-12-30
branch: fix/native-held-file-gaps
touches:
  - rust/crates/openblade-platform-windows/src/function_row_hook.rs
  - rust/crates/openblade-platform-windows/src/function_row_hook/executor.rs
  - tools/openblade-windows-host/src/driver_trust.rs
  - tools/openblade-windows-host/src/session_native/keyboard_driver/row/actions.rs
  - tools/openblade-windows-host/src/session_native/keyboard_driver/row/pump.rs
  - tools/openblade-windows-host/src/windows/scm/installed/display_brightness_mutation.rs
---

## Decided
- A recovery-only Service (`ReadCustody::unclean_end`) refuses a brightness press at its admission and just before the IOCTL. Every mailbox write is refused by `activate_mutation`; this input does not pass that lane. Its releases still go.
- A refresh of a held brightness key that was certainly not sent keeps the hold, in the Windows hook and the Razer-driver pump. A release that is due comes before queued keys.

## Tried and ruled out
- The published `writesBlocked` as the authority: it is a projection of the same fact and can be older than it.

## Watch out
- The cooling pad does not ask for the recovery-only fact. Neither does managed (`CoolingPadWriteAdmission`): the pad is its own USB device with its own store.
- A new hardware path that does not go through `ReadSource::mutate` must check `unclean_end` itself.
