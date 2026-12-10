---
title: "Targets-first fan entry only for out-of-range stored targets (#1032)"
author: Jack
date: 2026-12-10
branch: fix/rz09-0409-automatic-to-fixed-fans
cost: { minutes: 35, tokens: 493737 }
touches:
  - docs/experimental-blade-reference.md
  - docs/source-reviewed-blades-issue-949.md
  - docs/source-reviewed-thermal-967.md
  - tests/OpenBlade.Protocol.Tests/Blade18FanAckTests.cs
  - tests/OpenBlade.Protocol.Tests/Blade18FixedFanTests.cs
  - tests/OpenBlade.Protocol.Tests/Blade18ManualCurveTests.cs
  - tests/OpenBlade.Protocol.Tests/ExperimentalThermalExpansionTests.cs
  - tests/OpenBlade.Protocol.Tests/SourceReviewedBladeModelTests.DynamicFanRanges.cs
  - tests/OpenBlade.Protocol.Tests/SourceReviewedBladeModelTests.LegacyCurves.cs
  - tests/OpenBlade.Protocol.Tests/SourceReviewedBladeModelTests.Rz090301Fans.cs
---

## Decided
- Entry from Automatic into Fixed or curve fans keeps the old order (both manual flags, then the targets) whenever both stored 0D/81 targets fall in a range the model admits. That is the same static-envelope admission the old entry used (`SupportsExperimentalFanTarget` with no exact range), so every entry that worked before runs the same commands.
- Only stored targets that old entry always rejected (issue #1032, RZ09-0409) take targets-first entry: the targets are written and confirmed with both flags at Automatic, then the flags are set, then the targets are re-read exactly.
- The owner chose this narrowing ("Only when out of range") after review. It supersedes the 2026-12-09 "targets first for every Automatic entry" decision.

## Tried and ruled out
- Targets-first for every entry from Automatic. Two controller risks are only simulated, not proven safe on hardware: a flag write that replaces the targets leaves the fans manual with writes paused, and an EC that ignores 0D/01 in Automatic. Synapse's cleanUpDevice 0D/01 in Automatic writes one zone, swallows errors and never reads back, so it shows acceptance, not retention.
- Gating on the active dynamic range. The old Automatic baseline read used no exact range, so gating on activeRange sends some previously working entries targets-first.

## Watch out
- The in-range branch must keep the per-flag 0D/83 read, curve re-projection, and `ReadFanTargetsAsync` staged readback. Dropping them cut DynamicFanUpdates from 53 to 43 exchanges and broke the Rz090301 metadata tests, which are the guard.
- Prove "unchanged" by running the pre-change tests against the new code: only tests that start from Automatic with out-of-range stored targets may change.
- The prebuilt openblade_ffi.dll provenance pins productVersion. After a version bump, local tests fail with native category 107 until the obj/ provenance matches. The Rust source is unchanged, so this is not a code failure.
