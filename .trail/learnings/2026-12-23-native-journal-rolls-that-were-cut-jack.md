---
title: Native journal rolls that were cut off
author: Jack
date: 2026-12-23
branch: fix/native-journal-roll-repair
touches:
  - docs/windows-native-package-epochs.md
  - docs/windows-native-thermal-mutation.md
  - docs/windows-rust-development-service.md
  - docs/windows-rust-thermal-history.md
  - rust/crates/openblade-domain/src/thermal_history.rs
  - src/OpenBlade.NativeCustody/WindowsNativeThermalHistory.cs
  - tests/OpenBlade.Deployment.Tests/NativeHandbackTests.cs
  - tests/OpenBlade.Setup.Tests/SetupNativePackageTransactionTests.UncleanEnds.cs
  - tools/openblade-windows-host/src/diagnostic_export.rs
  - tools/openblade-windows-host/src/diagnostic_export/archive.rs
---

## Decided
- A cut roll is judged from the old journal alone: its files are a prefix of segment, checkpoint, roll, `.rollover`; all but the last hold the exact derived bytes; the last holds anything up to its length. No `.pending`, a settled tail, no owned fan. Rust (`Roll::unfinished`) and C# (`WindowsNativeThermalHistory.Read`) share the cases in `native-unclean-ends-v1.json`.
- Only the process that created the files finishes the roll (`Store::rolling`). A later process reads the old journal and changes nothing; Setup retires over it with a proven exit and changes none of the files.
- Setup commits to the digests of those files with `OpenBlade.ThermalHistory.v2`. The handback schema did not change.

## Tried and ruled out
- "The process whose own run is open may finish the roll": it also accepted files that the process had not created itself.
- Letting the next process finish the roll: it is recovery-only, and Setup would find other files than before.

## Watch out
- `OwnerRoot::new(tag)` names its folder by tag and process id. Two parallel tests with one tag delete each other's files; it looks like a sharing violation.
- A stage that admits writes after a crash must finish the roll before its first row.
- A complete foreign file of the next roll cannot be told from a cut one while it is the last.
