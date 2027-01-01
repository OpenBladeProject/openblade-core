---
title: "Native pins check every ancestor's final path, not only the leaf"
author: Jack
date: 2026-11-30
branch: fix/native-rust-pins-attribute-ancestors
touches:
  - docs/windows-rust-development-service.md
  - rust/crates/openblade-platform-windows/src/battery_report/custody.rs
  - tools/openblade-windows-host/src/configuration_writer/scratch/run_marker/tests.rs
  - tools/openblade-windows-host/src/windows_protected_path.rs
  - tools/openblade-windows-host/src/windows_protected_path/pin_tests.rs
---

## Decided
- The native pins (`windows_protected_path::pin_root` in the host and `battery_report::custody::pin_directories`) check the final path of the leaf and of every retained ancestor handle against its expected prefix, after the leaf opens. This supersedes the earlier note that only the leaf's final path is checked.
- The held leaf freezes its real ancestry (NTFS refuses to rename a directory with an open handle below it), but before the leaf opens an attribute-only ancestor can be swapped: hold P and N, move N out of P, rename P to P.old, create a new P, move N back in. The leaf's own final path then still matches, while the held P handle is P.old. Only the ancestor checks refuse that.
- Seams: `pin_root_observed` and `pin_directories_observed` take an `opened(count)` callback after each non-leaf open; the moved-ancestor and swap tests run unconditionally through them.
- Tests that pin under `%TEMP%` must use `long_temp_dir()`; `std::env::temp_dir()` can be an 8.3 alias (RUNNER~1) the pin refuses. This applies to `configuration_writer/scratch/run_marker/tests.rs` too.
- The final-path compare folds ASCII letters only, so a path whose non-ASCII letters differ in case from the disk is refused (fails closed, documented).

## Tried and ruled out
- Aliasing only the fixture directory with an 8.3 name does not test the leaf check: the ancestor check refuses it first. A mutant that skipped the custody leaf compare survived until a test requested the leaf by its own short name with long-named parents.

## Watch out
- The leaf-only alias tests are conditional on the volume creating 8.3 names; on a volume without them, only the unconditional moved/swap seam tests cover the compare.
