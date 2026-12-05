---
title: Source-reviewed controller policy matches validated models (issue 1031)
author: Jack
date: 2026-12-04
branch: fix/1031-source-reviewed-chroma-coexistence
cost: { minutes: 23, tokens: 291714 }
touches:
  - CHANGELOG.md
  - Directory.Build.props
  - docs/source-reviewed-blade-models.md
  - src/OpenBlade.Protocol/ExperimentalBladeFactory.cs
  - tests/OpenBlade.Protocol.Tests/ExperimentalBladeFactoryTests.ControllerAdmission.cs
  - tests/OpenBlade.Protocol.Tests/ExperimentalBladeFactoryTests.KeyboardLayoutMetadata.cs
  - tests/OpenBlade.Protocol.Tests/ExperimentalBladeFactoryTests.cs
  - tests/OpenBlade.Service.Tests/ExperimentalBladeBatteryIntegrationTests.cs
  - src/OpenBlade.Protocol/SourceReviewedHardwareAccessGuard.cs
  - tests/OpenBlade.Protocol.Tests/SourceReviewedHardwareAccessGuardTests.cs
---

## Decided
The owner decided on 2026-12-04 that validated and source-reviewed models make no difference in runtime controller handling. ExperimentalBladeFactory now uses ControllerExclusivityPolicy.Advisory for probe, open, write-pause recovery and its WindowsRazerHidSession. Before, it used Strict, so issue 1031's RZ09-0483 stopped at ConflictCheck with only Chroma SDK services and the RGS updater running. Service write gates are model-agnostic: thermal convergence, CompetingControllerProcesses, HyperBoost blockers, power, session, ownership and readback. The evidence labels (SourceReviewed vs physically validated) stay separate.

## Tried and ruled out
A narrower guard that only exempted the Chroma SDK services and the verified RGS service (the HyperBoost NonThermalControllers set). The owner rejected it in favor of full advisory parity.

## Watch out
The advisory probe reports ConflictCheckPassed=false with Ready, the same as BatteryValidationFactory.ProbeWindowsForService. Do not read it as a failed check. In this worktree environment rustc has no rustup proxy: building OpenBlade.Core.Native needs shims that strip the "+1.99.1" selector, RUSTC set to the toolchain rustc.exe, and `cargo fetch --locked` once. A native payload copied from another worktree causes false IdentityBlocked test failures.
