---
title: A brightness key-up a restarted Service refuses
author: Jack
date: 2026-12-30
branch: fix/native-held-file-gaps
touches:
  - rust/crates/openblade-platform-windows/src/function_row_hook.rs
  - rust/crates/openblade-platform-windows/src/function_row_hook/executor.rs
  - rust/crates/openblade-platform-windows/src/function_row_hook/executor_tests.rs
  - tools/openblade-windows-host/src/driver_trust.rs
  - tools/openblade-windows-host/src/driver_trust/package.rs
  - tools/openblade-windows-host/src/driver_trust/tests.rs
  - tools/openblade-windows-host/src/driver_trust/windows.rs
  - tools/openblade-windows-host/src/session_native/keyboard_driver/relay/endpoint.rs
  - tools/openblade-windows-host/src/session_native/keyboard_driver/row/actions.rs
  - tools/openblade-windows-host/src/session_native/keyboard_driver/row/pump.rs
  - tools/openblade-windows-host/src/session_native/keyboard_driver/row/tests.rs
  - tools/openblade-windows-host/src/windows/scm/installed/display_brightness_hid.rs
  - tools/openblade-windows-host/src/windows/scm/installed/display_brightness_hid_tests.rs
  - tools/openblade-windows-host/src/windows/scm/installed/display_brightness_mutation.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/display_brightness.rs
---

## Decided
- A brightness key-up that the Service certainly did not submit keeps the Agent's hold and is asked for again once a second (`executor::RELEASE_RETRY`), in the Windows hook's worker and the Razer-driver pump. Only the run's final reset fails on it. One that may have been submitted is never sent again.
- In the Service, a release no press of this process owes needs only the committed epoch and the mailbox custody (`may_release_display_brightness`), not a press's device, controller, session or record checks. Managed asks for less still: only its gate and Fan Stop.
- OpenBlade's own hash of a driver package reads through `Unlocked`, like the package read.

## Tried and ruled out
- Full press admission for an unowed release: after a crash of the Service, a Razer app or a changed session left the key asserted and turned the function row off.
- Reading the asserted usage first: the display-brightness driver API has no such read.

## Watch out
- `WinVerifyTrust` and `CryptCATAdminCalcHashFromFileHandle2` cannot read past a byte-range lock, so a lock present at verification still refuses the driver. An open that shares nothing refuses it too.
- A withdrawn call keeps its place on the brightness lane until the running call ends, so a press right after one can be refused for lack of a place.
