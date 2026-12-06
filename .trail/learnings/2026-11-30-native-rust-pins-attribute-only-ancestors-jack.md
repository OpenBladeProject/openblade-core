---
title: "Native Rust pins: attribute-only ancestors (#1022)"
author: Jack
date: 2026-11-30
branch: fix/native-rust-pins-attribute-ancestors
touches:
  - tools/openblade-windows-host/src/windows_protected_path.rs
  - rust/crates/openblade-platform-windows/src/battery_report/custody.rs
  - docs/windows-rust-development-service.md
---

## Decided
- Rust half of #1022. `windows_protected_path::pin_root` opens the drive and every non-leaf ancestor with `ANCESTOR_ACCESS` (READ_CONTROL | FILE_READ_ATTRIBUTES | SYNCHRONIZE, all shares), which NTFS neither checks nor records for sharing, so a standard user holding C:\ or ProgramData share-none cannot fail a pin. Only the leaf keeps the share-accounted `open_directory` pin (FILE_GENERIC_READ, share read/write, no delete sharing); a held leaf still returns 32 (contention).
- After the leaf opens, `pin_root` requires the leaf's GetFinalPathNameByHandle path to equal the requested path (`require_final_path`, ASCII case-insensitive, the same helper the drive SUBST check now uses). That closes the window in which the newest attribute-only ancestor can be renamed before the leaf freezes it, and refuses 8.3 spellings.
- `pin_root` signature, error kinds and every caller's owner/DACL, reparse, volume and NTFS checks are unchanged. Two callers open records relative through an ancestor (mailbox_read's anchor, candidate_receipt's scratch ancestor); a relative NtCreateFile needs no access on its parent, so they work unchanged and say so in a comment.
- The same contract applied to `openblade-platform-windows` `custody::pin_directories` (battery report, Agent diagnostics, System32 pin for powercfg): ancestors FILE_READ_ATTRIBUTES, leaf FILE_READ_DATA share read/write, leaf final-path check, and it now refuses a bare drive path. It has no owner/DACL checks, as before.
- Test seam: `pin_root_observed(root, opened)` calls `opened(ancestor_count)` after each ancestor; the fixture test renames an ancestor there to prove the final-path check.

## Tried and ruled out
- Checking identity by re-opening the requested path instead of comparing final paths: alias-tolerant, but it diverges from the C# side, which compares final paths, and production paths come from known folders in long form.
- Changing the generation/app directory opens in native_package, thermal-history or the scratch receiver: those are inner pins opened by callers with `open_directory`, a separate contract; left share-accounted.

## Watch out
- `std::env::temp_dir()` can return a short alias (RUNNER~1 on hosted runners). Anything pinned through `pin_root` or `pin_directories` must start from `long_temp_dir()` (host: `windows_protected_path`, crate: `custody`), or the final-path check refuses it. TestStore::new now does.
- `windows_protected_path.rs` is also included through `#[path]` by `tests/candidate_receipt_offline.rs` and `tests/fixtures/candidate_receipt.rs`, so its child test module needs an explicit `#[path]`.
- A test that holds an ancestor share-none and then expects the pin to block that ancestor's rename gets 32 from its own hold, not 5; drop the hold first.
- A Users-readable leaf (the public native root, System32 for powercfg) can still be held share-none and delays the pin; see docs/windows-native-origin-status.md on the C# branch.
- The scratch-candidate-receipt and service-metadata-only-v1 clippy lanes fail in files this change does not touch (retained_process path, dead code); they are not in the CI lint matrix.
